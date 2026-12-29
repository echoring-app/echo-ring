//! The Wheel page's list of sounds: what is already on a wheel is greyed and says where,
//! and one click puts a sound in the next free slot.

use super::*;

const FLASH: Duration = Duration::from_millis(1600);
const NOTE: Duration = Duration::from_secs(8);
const ROW: f32 = 38.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Show {
    #[default]
    All,
    Free,
    Used,
    Actions,
}

#[derive(Default)]
pub(super) struct SmartList {
    show: Show,
    tag: String,
    /// A slot to point at for a moment: page, slot, since when.
    flash: Option<(usize, usize, Instant)>,
    note: Option<Note>,
    /// The line with the page's name, key, order and Delete is open.
    pub edit_page: bool,
}

/// What just happened, with a way back.
struct Note {
    text: String,
    changes: Vec<Change>,
    when: Instant,
    /// Leaving this page takes it away.
    tab: Tab,
}

struct Change {
    page: usize,
    slot: usize,
    old: String,
    new: String,
}

struct Item {
    id: String,
    label: String,
    icon: String,
    action: bool,
    /// Page and slot, once for each page.
    on: Vec<(usize, usize)>,
}

enum Line {
    Head(String, usize),
    Sound(usize),
}

enum Click {
    Add(String),
    Show(usize, usize),
}

/// The slots of every page that hold each id. Slots hidden by "Slots per page" do not count.
fn places(cfg: &Config) -> HashMap<&str, Vec<(usize, usize)>> {
    let mut out: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
    for (p, page) in cfg.wheel.pages.iter().enumerate() {
        for (i, id) in page.slots.iter().enumerate().take(cfg.wheel.slot_count()).filter(|(_, id)| !id.is_empty()) {
            let on = out.entry(id).or_default();
            if on.last().is_none_or(|(last, _)| *last != p) {
                on.push((p, i));
            }
        }
    }
    out
}

impl SettingsApp {
    pub(super) fn page_name(&self, p: usize) -> String {
        match self.cfg.wheel.pages.get(p).map(|p| p.name.trim()) {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => tr("Page {}").replace("{}", &(p + 1).to_string()),
        }
    }

    /// How many slots of the page hold something that still exists.
    pub(super) fn page_fill(&self, p: usize) -> usize {
        self.cfg.wheel.pages[p].slots.iter().take(self.cfg.wheel.slot_count()).filter(|s| self.slot_display(s).is_some()).count()
    }

    pub(super) fn next_free_slot(&self, p: usize) -> Option<usize> {
        let slots = &self.cfg.wheel.pages[p].slots;
        (0..self.cfg.wheel.slot_count()).find(|&i| slots.get(i).is_none_or(|s| self.slot_display(s).is_none()))
    }

    /// Is this slot being pointed at?
    pub(super) fn slot_flash(&mut self, p: usize, ctx: &egui::Context) -> Option<usize> {
        let (page, slot, since) = self.smart.flash?;
        match FLASH.checked_sub(since.elapsed()) {
            Some(left) => {
                ctx.request_repaint_after(left);
                (page == p).then_some(slot)
            }
            None => {
                self.smart.flash = None;
                None
            }
        }
    }

    fn wheel_note(&mut self, text: String, changes: Vec<Change>) {
        // One message at a time, and Ctrl+Z always means the last one.
        self.removed = None;
        self.smart.note = Some(Note { text, changes, when: Instant::now(), tab: self.tab });
    }

    /// A few words at the bottom of the page, for a moment.
    pub(super) fn note(&mut self, text: String) {
        self.wheel_note(text, Vec::new());
    }

    /// The pages moved or one is gone: what was remembered by number no longer holds.
    pub(super) fn wheel_pages_changed(&mut self) {
        self.wheel_sel = None;
        self.smart.flash = None;
        self.smart.note = None;
    }

    fn change_slots(&mut self, page: usize, new: Vec<(usize, String)>, text: String) {
        let slots = &mut self.cfg.wheel.pages[page].slots;
        let changes = new.into_iter().map(|(slot, new)| Change { page, slot, old: std::mem::replace(&mut slots[slot], new.clone()), new }).collect();
        self.wheel_note(text, changes);
        self.wheel_sel = None;
    }

    /// Put something in a slot. `None`: the chosen slot, or the next free one.
    pub(super) fn wheel_add(&mut self, id: &str, slot: Option<usize>) {
        let p = self.page;
        let page = self.page_name(p);
        let Some((label, _)) = self.slot_display(id) else { return };
        let at = self.cfg.wheel.pages[p].slots.iter().take(self.cfg.wheel.slot_count()).position(|s| s == id);
        if let Some(at) = at {
            // Never twice on one page: dropping it elsewhere moves it.
            match slot {
                Some(to) if to != at => self.wheel_swap(at, to),
                _ => {
                    self.smart.flash = Some((p, at, Instant::now()));
                    self.wheel_note(tr("{a} is already on {b}").replace("{a}", &label).replace("{b}", &page), Vec::new());
                }
            }
            return;
        }
        let Some(to) = slot.or(self.wheel_sel).or_else(|| self.next_free_slot(p)) else {
            self.wheel_note(tr("{} is full. Click a slot to replace it.").replace("{}", &page), Vec::new());
            return;
        };
        let text = match self.slot_display(&self.cfg.wheel.pages[p].slots[to]) {
            Some((old, _)) => tr("{a} replaced {b}").replace("{a}", &label).replace("{b}", &old),
            None => tr("{a} added to {b}").replace("{a}", &label).replace("{b}", &page),
        };
        self.change_slots(p, vec![(to, id.to_string())], text);
        self.smart.flash = Some((p, to, Instant::now()));
    }

    pub(super) fn wheel_swap(&mut self, a: usize, b: usize) {
        if a == b {
            return;
        }
        let p = self.page;
        let slots = &self.cfg.wheel.pages[p].slots;
        let new = vec![(a, slots[b].clone()), (b, slots[a].clone())];
        let text = if self.slot_display(&slots[b]).is_some() { tr("Slots swapped") } else { tr("Slot moved") };
        self.change_slots(p, new, text.to_string());
        self.smart.flash = Some((p, b, Instant::now()));
    }

    fn undo_wheel(&mut self) {
        let Some(n) = self.smart.note.take() else { return };
        for c in n.changes {
            // A slot that got something else meanwhile keeps it.
            if let Some(slot) = self.cfg.wheel.pages.get_mut(c.page).and_then(|p| p.slots.get_mut(c.slot)).filter(|s| **s == c.new) {
                *slot = c.old;
            }
        }
    }

    /// "Airhorn added to ARC  Undo", over the bottom of the page.
    pub(super) fn wheel_note_ui(&mut self, ctx: &egui::Context) {
        let Some(n) = &self.smart.note else { return };
        let Some(left) = NOTE.checked_sub(n.when.elapsed()).filter(|_| self.tab == n.tab) else {
            self.smart.note = None;
            return;
        };
        ctx.request_repaint_after(left);
        let can_undo = !n.changes.is_empty();
        let mut undo = can_undo && !ctx.egui_wants_keyboard_input() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z));
        egui::Area::new(egui::Id::unique("wheel-note")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(106.0, -80.0)).show(ctx, |ui| {
            egui::Frame::new().fill(pal().bar).corner_radius(12).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(ellipsize(&n.text, 80)).size(14.5).color(Color32::WHITE));
                    if can_undo {
                        ui.add_space(8.0);
                        let b = egui::Button::new(RichText::new(tr("Undo")).font(semibold(14.5)).color(Color32::WHITE)).fill(BAR_ACCENT).stroke(egui::Stroke::NONE).corner_radius(8).min_size(egui::vec2(84.0, 30.0));
                        undo |= ui.add(b).on_hover_text("Ctrl+Z").clicked();
                    }
                });
            });
        });
        if undo {
            self.undo_wheel();
        }
    }

    /// Above the wheel: where the next sound goes, and what can be done with the chosen slot.
    pub(super) fn wheel_guide(&mut self, ui: &mut egui::Ui, width: f32) {
        let p = self.page;
        let n = self.cfg.wheel.slot_count();
        let current = self.wheel_sel.and_then(|s| self.slot_display(&self.cfg.wheel.pages[p].slots[s]));
        let text = match (self.wheel_sel, &current) {
            (Some(_), Some((l, _))) => tr("Pick a sound to replace {}").replace("{}", l),
            (Some(s), None) => format!("{}: {}", slot_name(s, n), tr("pick a sound")),
            _ => match n - self.page_fill(p) {
                0 => tr("This page is full. Click a slot to replace it.").to_string(),
                1 => tr("The next sound goes in the dashed slot. 1 free slot.").to_string(),
                f => tr("The next sound goes in the dashed slot. {} free slots.").replace("{}", &f.to_string()),
            },
        };
        ui.allocate_ui_with_layout(egui::vec2(width, 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(s) = self.wheel_sel {
                if ui.button(tr("Cancel")).clicked() {
                    self.wheel_sel = None;
                }
                if let Some((l, _)) = &current {
                    if ui.button(RichText::new(tr("Remove")).color(pal().danger)).clicked() {
                        let text = tr("{a} removed from {b}").replace("{a}", l).replace("{b}", &self.page_name(p));
                        self.change_slots(p, vec![(s, String::new())], text);
                    }
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(text).size(13.5).color(pal().soft)).wrap());
            });
        });
    }

    fn wheel_items(&self, on: &HashMap<&str, Vec<(usize, usize)>>) -> Vec<Item> {
        let mut actions = vec![STOP_ALL_SLOT.to_string(), LAST_REPLAY_SLOT.into(), SAVE_REPLAY_SLOT.into()];
        if self.cfg.replay.long {
            actions.push(SAVE_LONG_REPLAY_SLOT.into());
        }
        actions.extend(LiveVoice::ALL.map(|v| v.slot()));
        actions.extend(self.cfg.tags().into_iter().map(|t| format!("{}{t}", echo_ring::config::RANDOM_SLOT_PREFIX)));
        let q = self.wheel_search.trim().to_lowercase();
        let tag = self.smart.tag.to_lowercase();
        let find = |id: &str| on.get(id).cloned().unwrap_or_default();
        let mut sounds: Vec<(String, Item)> = self
            .cfg
            .sounds
            .iter()
            .filter(|s| tag.is_empty() || s.tags.iter().any(|t| t.to_lowercase() == tag))
            .map(|s| (s.label().to_lowercase(), s))
            .filter(|(l, s)| q.is_empty() || l.contains(&q) || s.tags.iter().any(|t| t.to_lowercase().contains(&q)))
            .map(|(l, s)| (l, Item { id: s.id.clone(), label: s.label().to_string(), icon: s.icon.clone().unwrap_or_default(), action: false, on: find(&s.id) }))
            .collect();
        sounds.sort_by(|a, b| a.0.cmp(&b.0));
        let actions = actions
            .into_iter()
            .filter(|_| tag.is_empty())
            .filter_map(|id| self.slot_display(&id).map(|(label, icon)| Item { on: find(&id), id, label, icon, action: true }))
            .filter(|x| q.is_empty() || x.label.to_lowercase().contains(&q));
        sounds.into_iter().map(|(_, x)| x).chain(actions).collect()
    }

    pub(super) fn smart_list(&mut self, ui: &mut egui::Ui, height: f32) {
        let c = pal();
        let p = self.page;
        let mut enter = false;
        ui.horizontal(|ui| {
            let combo = 128.0;
            let r = ui.add(egui::TextEdit::singleline(&mut self.wheel_search).hint_text(tr("Search name or tag")).desired_width(ui.available_width() - combo - 8.0).margin(egui::Margin::symmetric(10, 8)));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !self.wheel_search.trim().is_empty() {
                enter = true;
                r.request_focus();
            }
            let tags = self.cfg.tags();
            if !tags.iter().any(|t| *t == self.smart.tag) {
                self.smart.tag.clear();
            }
            let text = if self.smart.tag.is_empty() { tr("All tags").to_string() } else { ellipsize(&self.smart.tag, 13) };
            egui::ComboBox::from_id_salt("wheel-tag").width(combo).selected_text(text).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.smart.tag, String::new(), tr("All tags"));
                for t in tags {
                    ui.selectable_value(&mut self.smart.tag, t.clone(), t);
                }
            });
        });
        let items = self.wheel_items(&places(&self.cfg));
        let count = |f: &dyn Fn(&Item) -> bool| items.iter().filter(|x| f(x)).count();
        let free = |x: &Item| !x.action && x.on.is_empty();
        let used = |x: &Item| !x.action && !x.on.is_empty();
        let here = |x: &Item| x.on.iter().any(|(q, _)| *q == p);
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (show, name, n) in [
                (Show::All, "All", items.len()),
                (Show::Free, "Not on a wheel", count(&free)),
                (Show::Used, "On a wheel", count(&used)),
                (Show::Actions, "Actions", count(&|x| x.action)),
            ] {
                if filter_chip(ui, tr(name), n, self.smart.show == show).clicked() {
                    self.smart.show = show;
                }
            }
        });
        ui.add_space(2.0);
        let mut lines = Vec::new();
        let mut group = |name: String, f: &dyn Fn(&Item) -> bool| {
            let rows: Vec<Line> = items.iter().enumerate().filter(|(_, x)| f(x)).map(|(i, _)| Line::Sound(i)).collect();
            if !rows.is_empty() {
                lines.push(Line::Head(name, rows.len()));
                lines.extend(rows);
            }
        };
        match self.smart.show {
            Show::Free => group(tr("Not on a wheel yet").into(), &free),
            Show::Used => {
                group(format!("{} ({})", tr("On this page"), self.page_name(p)), &|x| used(x) && here(x));
                group(tr("On another page").into(), &|x| used(x) && !here(x));
            }
            _ => {}
        }
        if self.smart.show == Show::All {
            group(tr("All sounds, A to Z").into(), &|x| !x.action);
        }
        if matches!(self.smart.show, Show::All | Show::Actions) {
            group(tr("Actions, voices and random").into(), &|x| x.action);
        }
        let mut click = None;
        if enter {
            click = lines.iter().find_map(|l| if let Line::Sound(i) = l { Some(Click::Add(items[*i].id.clone())) } else { None });
        }
        let list = egui::Frame::new().fill(c.card).stroke(egui::Stroke::new(1.0, c.line)).corner_radius(10).inner_margin(1.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_width(ui.available_width());
            if lines.is_empty() {
                ui.set_min_height(height);
                ui.add_space(28.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(tr("No sound matches. Clear the search or choose another filter.")).color(c.soft)));
                return;
            }
            egui::ScrollArea::vertical().id_salt("wheel-sounds").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show_rows(ui, ROW, lines.len(), |ui, rows| {
                for line in &lines[rows] {
                    match line {
                        Line::Head(name, n) => {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
                            let g = ui.painter().layout_no_wrap(n.to_string(), egui::FontId::proportional(13.0), c.soft);
                            ui.painter().galley(egui::pos2(r.right() - 14.0 - g.size().x, r.center().y - g.size().y / 2.0), g, c.soft);
                            paint_text(ui.painter(), r.shrink2(egui::vec2(14.0, 0.0)), name, semibold(13.0), c.ink);
                            ui.painter().hline(r.x_range(), r.bottom() - 0.5, egui::Stroke::new(1.0, c.line));
                        }
                        Line::Sound(i) => {
                            if let Some(x) = self.smart_row(ui, &items[*i]) {
                                click = Some(x);
                            }
                        }
                    }
                }
            });
        });
        self.tour_spot(tour::Spot::WheelSounds, list.response.rect.intersect(ui.clip_rect()));
        match click {
            Some(Click::Add(id)) => self.wheel_add(&id, None),
            Some(Click::Show(page, slot)) => {
                self.page = page;
                self.wheel_sel = None;
                self.smart.flash = Some((page, slot, Instant::now()));
            }
            None => {}
        }
    }

    /// Icon, name, the wheels it is on, and "+". Click to add, or drag onto the wheel.
    fn smart_row(&mut self, ui: &mut egui::Ui, x: &Item) -> Option<Click> {
        let c = pal();
        let here = x.on.iter().find(|(p, _)| *p == self.page).copied();
        let grey = !x.on.is_empty();
        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::click_and_drag());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {}", tr("Add"), x.label)));
        resp.dnd_set_drag_payload(WheelDrag::Sound(x.id.clone()));
        let hot = resp.contains_pointer() || resp.has_focus();
        if hot {
            ui.painter().rect_filled(r.shrink2(egui::vec2(4.0, 1.0)), 7.0, c.hover);
        }
        let mut out = resp.clicked().then(|| Click::Add(x.id.clone()));
        let mut right = r.right() - 10.0;
        if here.is_none() {
            let b = egui::Rect::from_center_size(egui::pos2(right - 14.0, r.center().y), egui::vec2(28.0, 28.0));
            ui.painter().rect(b, 7.0, if hot { c.accent } else { Color32::TRANSPARENT }, egui::Stroke::new(1.0, if hot { c.accent } else { c.edge }), egui::StrokeKind::Inside);
            let s = egui::Stroke::new(1.6, if hot { Color32::WHITE } else { c.ink });
            ui.painter().hline(b.center().x - 5.0..=b.center().x + 5.0, b.center().y, s);
            ui.painter().vline(b.center().x, b.center().y - 5.0..=b.center().y + 5.0, s);
            right = b.left() - 6.0;
        }
        // Where it already is: this page first, then up to two others.
        let others: Vec<(usize, usize)> = x.on.iter().filter(|(p, _)| *p != self.page).copied().collect();
        let mut badges: Vec<(String, String, (usize, usize), bool)> = Vec::new();
        if let Some(at) = here {
            badges.push((tr("On this page").into(), tr("Show its slot").into(), at, true));
        }
        let room = if r.width() < 400.0 { 1 } else { 2 };
        for at in others.iter().take(room) {
            let name = self.page_name(at.0);
            badges.push((ellipsize(&name, 14), tr("Show it on {}").replace("{}", &name), *at, false));
        }
        if let Some(at) = others.get(room) {
            let names: Vec<String> = others[room..].iter().map(|(p, _)| self.page_name(*p)).collect();
            badges.push((format!("+{}", names.len()), names.join(", "), *at, false));
        }
        for (k, (text, tip, at, this)) in badges.into_iter().enumerate().rev() {
            let (ink, fill, edge) = if this { (c.ink, c.pick, c.link) } else { (c.ink, c.ctl, c.edge) };
            let g = ui.painter().layout_no_wrap(text, egui::FontId::proportional(12.5), ink);
            let b = egui::Rect::from_min_max(egui::pos2(right - g.size().x - 16.0, r.center().y - 12.5), egui::pos2(right, r.center().y + 12.5));
            let br = ui.interact(b, resp.id.with(k), egui::Sense::click()).on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
            let edge = if br.hovered() || br.has_focus() { c.link } else { edge };
            ui.painter().rect(b, 6.0, fill, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
            ui.painter().galley(egui::pos2(b.left() + 8.0, b.center().y - g.size().y / 2.0), g, ink);
            if br.clicked() {
                out = Some(Click::Show(at.0, at.1));
            }
            right = b.left() - 6.0;
        }
        let icon = egui::Rect::from_center_size(egui::pos2(r.left() + 24.0, r.center().y), egui::vec2(22.0, 22.0));
        let dim = if grey { 0.5 } else { 1.0 };
        let ctx = ui.ctx().clone();
        match self.icon_texture(&ctx, &x.icon) {
            Some(t) => {
                ui.painter().image(t, icon, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(dim));
            }
            None => {
                let letters: String = x.label.split(|ch: char| !ch.is_alphanumeric()).filter_map(|w| w.chars().next()).take(2).collect();
                ui.painter().rect_filled(icon, 6.0, c.ctl);
                ui.painter().text(icon.center(), egui::Align2::CENTER_CENTER, letters.to_uppercase(), semibold(11.0), c.ink.gamma_multiply(dim));
            }
        }
        paint_text(ui.painter(), egui::Rect::from_min_max(egui::pos2(r.left() + 44.0, r.top()), egui::pos2(right - 4.0, r.bottom())), &x.label, egui::FontId::proportional(14.5), if grey { c.soft } else { c.ink });
        out
    }
}

/// A rounded filter with its number of sounds.
fn filter_chip(ui: &mut egui::Ui, text: &str, n: usize, on: bool) -> egui::Response {
    let c = pal();
    let name = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.5), c.ink);
    let num = ui.painter().layout_no_wrap(n.to_string(), egui::FontId::proportional(13.5), c.soft);
    let (r, resp) = ui.allocate_exact_size(egui::vec2(name.size().x + num.size().x + 29.0, 30.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, text));
    let hot = resp.hovered() || resp.has_focus();
    ui.painter().rect(r, 15.0, if on { c.pick } else if hot { c.hover } else { Color32::TRANSPARENT }, egui::Stroke::new(1.0, if on || hot { c.link } else { c.edge }), egui::StrokeKind::Inside);
    let y = r.center().y - name.size().y / 2.0;
    let x = r.left() + 12.0 + name.size().x + 5.0;
    ui.painter().galley(egui::pos2(r.left() + 12.0, y), name, c.ink);
    ui.painter().galley(egui::pos2(x, y), num, c.soft);
    resp
}

/// A page of the wheel, with how full it is.
pub(super) fn page_tab(ui: &mut egui::Ui, name: &str, fill: usize, of: usize, on: bool) -> egui::Response {
    let c = pal();
    let (ink, soft) = if on { (Color32::WHITE, Color32::from_rgb(227, 232, 255)) } else { (c.ink, c.soft) };
    let name_g = ui.painter().layout_no_wrap(ellipsize(name, 24), egui::FontId::proportional(14.5), ink);
    let num = ui.painter().layout_no_wrap(format!("{fill}/{of}"), egui::FontId::proportional(12.0), soft);
    let (r, resp) = ui.allocate_exact_size(egui::vec2(name_g.size().x + num.size().x + 28.0, 34.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
    if on {
        ui.painter().rect_filled(r, 8.0, c.accent);
    } else if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 8.0, c.hover);
    }
    let x = r.left() + 11.0;
    let w = name_g.size().x;
    ui.painter().galley(egui::pos2(x, r.center().y - name_g.size().y / 2.0), name_g, ink);
    ui.painter().galley(egui::pos2(x + w + 6.0, r.center().y - num.size().y / 2.0 + 1.0), num, soft);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Wheel page without a window.
    struct Page {
        ctx: egui::Context,
        app: SettingsApp,
        texts: Vec<(String, egui::Pos2)>,
        time: f64,
    }

    impl Page {
        fn new(sounds: &[&str], slots: &[&str]) -> Self {
            let ctx = egui::Context::default();
            let mut app = SettingsApp::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
            app.tab = Tab::Wheel;
            app.cfg = Config::default();
            app.cfg.sounds = sounds.iter().map(|s| SoundEntry { id: s.to_lowercase(), name: Some(s.to_string()), ..Default::default() }).collect();
            app.cfg.wheel.slots = slots.len() as _;
            app.cfg.wheel.pages = ["One", "Two"].map(|n| WheelPage { name: n.into(), slots: slots.iter().map(|s| s.to_string()).collect(), hotkey: None }).to_vec();
            app.cfg.wheel.pages[1].slots.fill(String::new());
            let mut p = Self { ctx, app, texts: Vec::new(), time: 0.0 };
            for _ in 0..3 {
                p.frame(vec![]);
            }
            p
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 0.05;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, 760.0))), time: Some(self.time), events, ..Default::default() };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| {
                app.apply_theme(ui.ctx());
                app.wheel_tab(ui);
                app.wheel_note_ui(ui.ctx());
            });
            out.textures_delta.clear();
            self.texts.clear();
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape {
                    self.texts.push((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0));
                }
            }
        }

        /// The leftmost (on the wheel) or rightmost (in the list) place of a text.
        fn at(&self, text: &str, list: bool) -> egui::Pos2 {
            let all = self.texts.iter().filter(|(t, _)| t == text).map(|(_, p)| *p);
            let by = |a: &egui::Pos2, b: &egui::Pos2| a.x.total_cmp(&b.x);
            if list { all.max_by(by) } else { all.min_by(by) }.unwrap_or_else(|| panic!("{text} is not shown: {:?}", self.texts))
        }

        fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.frame(vec![button(from, true)]);
            for k in 1..=5 {
                self.frame(vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 5.0))]);
            }
            self.frame(vec![button(to, false)]);
            self.frame(vec![]);
        }

        fn click(&mut self, at: egui::Pos2) {
            self.drag(at, at);
        }

        /// The first four slots (a wheel has at least six).
        fn slots(&self, p: usize) -> Vec<&str> {
            self.app.cfg.wheel.pages[p].slots.iter().take(4).map(|s| s.as_str()).collect()
        }
    }

    #[test]
    fn click_adds_to_the_next_free_slot_and_undo_takes_it_back() {
        let mut p = Page::new(&["Alpha", "Bravo", "Coco"], &["alpha", "", "coco", ""]);
        p.click(p.at("Bravo", true));
        assert_eq!(p.slots(0), ["alpha", "bravo", "coco", ""]);
        // Never twice on one page.
        p.click(p.at("Bravo", true));
        assert_eq!(p.slots(0), ["alpha", "bravo", "coco", ""]);
        // Choose a slot on the wheel, then what replaces it; undo.
        p.app.cfg.wheel.pages[0].slots[1].clear();
        p.frame(vec![]);
        p.click(p.at("Alpha", false));
        assert_eq!(p.app.wheel_sel, Some(0));
        p.click(p.at("Bravo", true));
        assert_eq!(p.slots(0), ["bravo", "", "coco", ""]);
        p.app.undo_wheel();
        assert_eq!(p.slots(0), ["alpha", "", "coco", ""]);
    }

    #[test]
    fn dragging_from_the_list_and_between_slots() {
        let mut p = Page::new(&["Alpha", "Bravo", "Coco"], &["alpha", "", "coco", ""]);
        let (from, to) = (p.at("Bravo", true), p.at("Coco", false));
        p.drag(from, to);
        assert_eq!(p.slots(0), ["alpha", "", "bravo", ""]);
        let (from, to) = (p.at("Alpha", false), p.at("Bravo", false));
        p.drag(from, to);
        assert_eq!(p.slots(0), ["bravo", "", "alpha", ""]);
        // Dropping a sound that is already here moves it.
        let (from, to) = (p.at("Alpha", true), p.at("+", false));
        p.drag(from, to);
        assert_eq!(p.app.cfg.wheel.pages[0].slots.iter().filter(|s| *s == "alpha").count(), 1);
        assert_eq!(p.slots(0)[2], "");
    }

    #[test]
    fn the_label_opens_the_page_the_sound_is_on() {
        let mut p = Page::new(&["Alpha", "Bravo"], &["alpha", "", "", ""]);
        p.app.page = 1;
        p.frame(vec![]);
        p.click(p.at("One", true));
        assert_eq!(p.app.page, 0);
        assert!(matches!(p.app.smart.flash, Some((0, 0, _))));
        assert_eq!(p.slots(1), ["", "", "", ""]);
    }

    #[test]
    fn places_name_each_page_once_and_skip_hidden_slots() {
        let mut cfg = Config::default();
        cfg.wheel.slots = 6;
        let page = |s: &[&str]| WheelPage { name: String::new(), slots: s.iter().map(|x| x.to_string()).collect(), hotkey: None };
        cfg.wheel.pages = vec![page(&["", "a", "b", "a"]), page(&["b", "", "", "", "", "", "hidden"])];
        let on = places(&cfg);
        assert_eq!(on["a"], [(0, 1)]);
        assert_eq!(on["b"], [(0, 2), (1, 0)]);
        assert!(!on.contains_key("hidden") && !on.contains_key(""));
    }
}
