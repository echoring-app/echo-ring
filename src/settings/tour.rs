//! The tour after the first setup: six short steps, each next to the real button.
//!
//! The page behind is dimmed and cannot be clicked. The tour itself never goes online:
//! it points at Browse public without opening it.

use super::*;

/// What a step points at. Whoever draws it reports where it is (`tour_spot`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Spot {
    Add,
    FirstSound,
    WheelSounds,
    Share,
    ShareBar,
    Browse,
    Shortcuts,
    Settings,
}

/// One step: the page it is on and what it lights up. The bubble goes next to the last one.
const STEPS: [(Tab, &[Spot]); 6] = [
    (Tab::Sounds, &[Spot::Add]),
    (Tab::Sounds, &[Spot::FirstSound]),
    (Tab::Wheel, &[Spot::WheelSounds]),
    (Tab::Sounds, &[Spot::Share, Spot::ShareBar]),
    (Tab::Sounds, &[Spot::Browse]),
    (Tab::Sounds, &[Spot::Shortcuts, Spot::Settings]),
];
const SHARE_STEP: usize = 3;
pub(super) const BROWSE_STEP: usize = 4;
const BUBBLE: f32 = 348.0;
const GAP: f32 = 14.0;

impl SettingsApp {
    /// Say where something the tour points at was drawn in this frame.
    pub(super) fn tour_spot(&mut self, spot: Spot, rect: egui::Rect) {
        if self.tour_step.is_some() {
            self.tour_spots.push((spot, rect));
        }
    }

    pub(super) fn start_tour(&mut self) {
        // The list must show something to point at.
        self.sound_filter = SoundFilter::All;
        self.search.clear();
        self.tour_go(Some(0));
    }

    fn tour_go(&mut self, step: Option<usize>) {
        self.tour_step = step;
        self.tab = step.map_or(Tab::Sounds, |s| STEPS[s.min(STEPS.len() - 1)].0);
        // The share step shows the three choices.
        self.ticks.open = step == Some(SHARE_STEP);
        if step.is_none() {
            self.cfg.setup.tour_done = true;
        }
    }

    fn tour_text(&self, step: usize) -> (&'static str, String) {
        match step {
            0 => (tr("Add your sounds"), tr("Pick files on your PC or open what a friend sent you. You can also drop files anywhere on this window.").into()),
            1 => (tr("Play and change a sound"), tr("The triangle plays it for everyone, the headphones only for you. Click its name to change its hotkey, volume or icon on the right.").into()),
            2 => {
                let key = self.cfg.wheel.hotkey.trim();
                let text = if key.is_empty() { tr("Click a sound to put it on your wheel. In game, hold the wheel key, aim, and release to play.").to_string() } else { tr("Click a sound to put it on your wheel. In game, hold {}, aim, and release to play.").replace("{}", key) };
                (tr("Fill your wheel"), text)
            }
            3 => (tr("Share with friends"), tr("Click Share, tick sounds, then save them as a file, make a private link or publish them. Nothing goes online by itself.").into()),
            4 => (tr("Find new sounds"), tr("Browse public has sounds that other people published. Listen first, then add the ones you like.").into()),
            _ => (tr("Shortcuts and settings"), tr("Shortcuts has every key in one place. Settings has your devices, your voice and, in General, this tour.").into()),
        }
    }

    pub(super) fn tour(&mut self, ctx: &egui::Context) {
        let spots = std::mem::take(&mut self.tour_spots);
        let Some(step) = self.tour_step else { return };
        // The setup and what a friend sent come first.
        if self.wizard_step.is_some() || self.share.is_some() {
            return;
        }
        let step = step.min(STEPS.len() - 1);
        let (tab, wanted) = STEPS[step];
        if self.tab != tab || (step == SHARE_STEP && !self.ticks.open) {
            self.tour_go(Some(step));
            ctx.request_repaint();
        }
        let accent = self.accent();
        let screen = ctx.content_rect();
        let mut holes: Vec<egui::Rect> = Vec::new();
        for (_, r) in wanted.iter().filter_map(|w| spots.iter().find(|(s, _)| s == w)) {
            let r = r.expand(4.0).intersect(screen);
            match holes.last_mut() {
                // Side by side: one frame around both.
                Some(h) if h.intersects(r) => *h = h.union(r),
                _ if r.is_positive() => holes.push(r),
                _ => {}
            }
        }
        // Above the page, under the bubble.
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("tour-dim")));
        for r in around(screen, &holes) {
            p.rect_filled(r, 0.0, Color32::from_black_alpha(150));
        }
        for h in &holes {
            p.rect_stroke(*h, 4.0, egui::Stroke::new(2.0, accent), egui::StrokeKind::Outside);
        }

        let (pivot, pos) = place(screen, holes.last().copied());
        let (title, text) = self.tour_text(step);
        let last = step + 1 == STEPS.len();
        let mut next: Option<Option<usize>> = None;
        // A modal: neither the mouse nor the keyboard reaches the page behind.
        let id = egui::Id::unique("tour-bubble");
        let area = egui::Area::new(id).order(egui::Order::Foreground).pivot(pivot).fixed_pos(pos);
        let frame = egui::Frame::new().fill(pal().bg).stroke(egui::Stroke::new(1.0, accent)).corner_radius(12).inner_margin(14.0);
        egui::Modal::new(id).area(area).backdrop_color(Color32::TRANSPARENT).frame(frame).show(ctx, |ui| {
            ui.set_width(BUBBLE - 28.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).font(semibold(16.0)).color(pal().ink));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} / {}", step + 1, STEPS.len())).small().weak());
                });
            });
            ui.add_space(2.0);
            ui.label(text);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if !last && ui.button(tr("Skip the tour")).clicked() {
                    next = Some(None);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if last { tr("Got it") } else { tr("Next") };
                    if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(accent)).clicked() {
                        next = Some((!last).then_some(step + 1));
                    }
                    if step > 0 && ui.button(tr("Back")).clicked() {
                        next = Some(Some(step - 1));
                    }
                });
            });
        });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            next = Some(None);
        }
        if let Some(n) = next {
            self.tour_go(n);
            ctx.request_repaint();
        }
    }
}

/// The screen without the holes, as rectangles that do not overlap.
fn around(screen: egui::Rect, holes: &[egui::Rect]) -> Vec<egui::Rect> {
    let mut ys = vec![screen.top(), screen.bottom()];
    ys.extend(holes.iter().flat_map(|h| [h.top(), h.bottom()]));
    ys.sort_by(f32::total_cmp);
    let mut out = Vec::new();
    for y in ys.windows(2).filter(|y| y[1] > y[0]) {
        let mid = (y[0] + y[1]) / 2.0;
        let mut row: Vec<_> = holes.iter().filter(|h| h.top() < mid && mid < h.bottom()).collect();
        row.sort_by(|a, b| a.left().total_cmp(&b.left()));
        let mut x = screen.left();
        for h in row {
            if h.left() > x {
                out.push(egui::Rect::from_min_max(egui::pos2(x, y[0]), egui::pos2(h.left(), y[1])));
            }
            x = x.max(h.right());
        }
        if x < screen.right() {
            out.push(egui::Rect::from_min_max(egui::pos2(x, y[0]), egui::pos2(screen.right(), y[1])));
        }
    }
    out
}

/// Where the bubble goes: right of what it points at, else left, else below or above.
fn place(screen: egui::Rect, hole: Option<egui::Rect>) -> (egui::Align2, egui::Pos2) {
    use egui::{Align2, pos2};
    let Some(h) = hole else { return (Align2::CENTER_CENTER, screen.center()) };
    if h.right() + GAP + BUBBLE <= screen.right() {
        (Align2::LEFT_TOP, pos2(h.right() + GAP, h.top()))
    } else if h.left() - GAP - BUBBLE >= screen.left() {
        (Align2::RIGHT_TOP, pos2(h.left() - GAP, h.top()))
    } else {
        let x = h.left().min(screen.right() - BUBBLE - GAP).max(screen.left() + GAP);
        if h.center().y < screen.center().y { (Align2::LEFT_TOP, pos2(x, h.bottom() + GAP)) } else { (Align2::LEFT_BOTTOM, pos2(x, h.top() - GAP)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    #[test]
    fn the_dimmed_part_is_everything_but_the_holes() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));
        let a = Rect::from_min_size(pos2(500.0, 10.0), vec2(100.0, 40.0));
        let b = Rect::from_min_size(pos2(200.0, 30.0), vec2(150.0, 100.0));
        for holes in [vec![], vec![a], vec![a, b]] {
            let rects = around(screen, &holes);
            let area: f32 = rects.iter().map(|r| r.area()).sum();
            let open: f32 = holes.iter().map(|r| r.area()).sum();
            assert!((area + open - screen.area()).abs() < 1.0);
            assert!(rects.iter().all(|r| holes.iter().all(|h| !r.shrink(0.1).intersects(h.shrink(0.1)))));
        }
    }

    #[test]
    fn the_bubble_stays_beside_what_it_points_at() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0));
        for hole in [
            Rect::from_min_size(pos2(10.0, 400.0), vec2(180.0, 34.0)),
            Rect::from_min_size(pos2(700.0, 16.0), vec2(120.0, 36.0)),
            Rect::from_min_size(pos2(230.0, 100.0), vec2(400.0, 46.0)),
            Rect::from_min_size(pos2(230.0, 450.0), vec2(400.0, 100.0)),
        ] {
            let (pivot, pos) = place(screen, Some(hole));
            let bubble = pivot.anchor_size(pos, vec2(BUBBLE, 150.0));
            assert!(screen.contains_rect(bubble), "{hole:?} {bubble:?}");
            assert!(!bubble.intersects(hole), "{hole:?} {bubble:?}");
        }
    }
}
