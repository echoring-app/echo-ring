//! A small picture of Discord's Voice & Video page with the right settings, for the setup and
//! "Check Discord": the Studio profile, or Custom with the processing off. Drawn here rather than
//! a screenshot: it is sharp at any scaling, follows the language of the window, and cannot show
//! anybody's account or devices.

use super::*;

const BACK: Color32 = Color32::from_rgb(32, 32, 36);
const CARD: Color32 = Color32::from_rgb(42, 42, 47);
const EDGE: Color32 = Color32::from_rgb(78, 79, 88);
const TEXT: Color32 = Color32::from_rgb(230, 231, 235);
const SOFT: Color32 = Color32::from_rgb(165, 166, 175);
const BLURPLE: Color32 = Color32::from_rgb(88, 101, 242);
/// Around everything that must be set.
const MARK: Color32 = Color32::from_rgb(35, 165, 90);
const HEIGHT: f32 = 216.0;
/// Between the two ways, for the word "or".
const MIDDLE: f32 = 34.0;

pub(super) fn discord_picture(ui: &mut egui::Ui) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HEIGHT), egui::Sense::hover());
    // Screen readers get what the picture shows.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, tr("The right settings in Discord")));
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect_filled(rect, 10.0, BACK);
    let inner = rect.shrink(12.0);

    // The page, as in Discord's own list, and the microphone.
    let y = inner.top() + 14.0;
    let page = egui::Rect::from_min_size(inner.min, egui::vec2(140.0, 28.0));
    p.rect_filled(page, 6.0, Color32::from_rgb(52, 52, 58));
    microphone(&p, egui::pos2(page.left() + 15.0, y));
    line(&p, egui::pos2(page.left() + 28.0, y), tr("Voice & Video"), semibold(13.5), Color32::WHITE, page.width() - 34.0);
    line(&p, egui::pos2(page.right() + 14.0, y), tr("Input Device"), semibold(12.5), TEXT, 124.0);
    let list = egui::Rect::from_min_max(egui::pos2(page.right() + 142.0, y - 13.0), egui::pos2(inner.right() - 2.0, y + 13.0));
    field(&p, list, "CABLE Output (VB-Audio Virtual Cable)");

    let half = (inner.width() - MIDDLE) / 2.0;
    let top = inner.top() + 40.0;
    let card = |x: f32| egui::Rect::from_min_max(egui::pos2(x, top), egui::pos2(x + half, inner.bottom()));
    let (left, right) = (card(inner.left()), card(inner.right() - half));
    for (r, title) in [(left, tr("Simplest")), (right, tr("Everything off"))] {
        p.rect_filled(r, 8.0, CARD);
        line(&p, egui::pos2(r.left() + 12.0, r.top() + 16.0), title, semibold(13.5), Color32::WHITE, half - 24.0);
    }
    p.text(egui::pos2(inner.center().x, left.center().y), egui::Align2::CENTER_CENTER, tr("or"), semibold(14.0), SOFT);

    // Studio, among the three profiles.
    let x = left.left() + 12.0;
    let mut y = left.top() + 40.0;
    line(&p, egui::pos2(x, y), tr("Input Profile"), semibold(12.5), TEXT, half - 24.0);
    for (name, on) in [(tr("Voice Isolation"), false), (tr("Studio"), true), (tr("Custom"), false)] {
        y += 28.0;
        profile(&p, egui::pos2(x, y), name, on, half - 24.0);
    }

    // Custom, with what changes the sound off.
    let (x, end) = (right.left() + 12.0, right.right() - 12.0);
    let mut y = right.top() + 45.0;
    profile(&p, egui::pos2(x, y), tr("Custom"), true, half - 24.0);
    y += 38.0;
    line(&p, egui::pos2(x, y), tr("Noise Suppression"), semibold(12.5), TEXT, half - 112.0);
    field(&p, egui::Rect::from_min_max(egui::pos2(end - 82.0, y - 13.0), egui::pos2(end, y + 13.0)), tr("None"));
    y += 38.0;
    line(&p, egui::pos2(x, y), tr("Echo Cancellation"), semibold(12.5), TEXT, half - 74.0);
    switch_off(&p, egui::pos2(end, y));
}

/// One line of text, centred on `at.y`, cut with "…" when it is too long.
fn line(p: &egui::Painter, at: egui::Pos2, text: &str, font: egui::FontId, color: Color32, width: f32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let g = p.layout_job(job);
    let w = g.size().x;
    p.galley(egui::pos2(at.x, at.y - g.size().y / 2.0), g, color);
    w
}

/// One of the profiles; the chosen one is outlined.
fn profile(p: &egui::Painter, at: egui::Pos2, name: &str, on: bool, width: f32) {
    let c = at + egui::vec2(9.0, 0.0);
    if on {
        p.circle_filled(c, 8.0, BLURPLE);
        p.circle_filled(c, 3.2, Color32::WHITE);
    } else {
        p.circle_stroke(c, 7.5, egui::Stroke::new(1.2, EDGE));
    }
    let w = line(p, at + egui::vec2(25.0, 0.0), name, egui::FontId::proportional(13.5), if on { Color32::WHITE } else { SOFT }, width - 32.0);
    if on {
        let r = egui::Rect::from_min_max(at + egui::vec2(-4.0, -13.0), at + egui::vec2(33.0 + w, 13.0));
        p.rect_stroke(r, 7.0, egui::Stroke::new(2.0, MARK), egui::StrokeKind::Middle);
    }
}

/// A closed list with the value to choose.
fn field(p: &egui::Painter, r: egui::Rect, value: &str) {
    p.rect_filled(r, 6.0, Color32::from_rgb(26, 26, 30));
    p.rect_stroke(r, 6.0, egui::Stroke::new(2.0, MARK), egui::StrokeKind::Middle);
    line(p, egui::pos2(r.left() + 9.0, r.center().y), value, egui::FontId::proportional(12.5), TEXT, r.width() - 32.0);
    let c = egui::pos2(r.right() - 13.0, r.center().y);
    let s = egui::Stroke::new(1.6, TEXT);
    p.line_segment([c + egui::vec2(-4.0, -2.0), c + egui::vec2(0.0, 2.0)], s);
    p.line_segment([c + egui::vec2(0.0, 2.0), c + egui::vec2(4.0, -2.0)], s);
}

/// A switch that must be off, its right end at `right`.
fn switch_off(p: &egui::Painter, right: egui::Pos2) {
    let r = egui::Rect::from_min_max(egui::pos2(right.x - 38.0, right.y - 10.0), egui::pos2(right.x, right.y + 10.0));
    p.rect_filled(r, 10.0, Color32::from_rgb(26, 26, 30));
    p.circle_filled(egui::pos2(r.left() + 11.0, r.center().y), 6.5, Color32::WHITE);
    p.rect_stroke(r, 10.0, egui::Stroke::new(2.0, MARK), egui::StrokeKind::Middle);
}

fn microphone(p: &egui::Painter, c: egui::Pos2) {
    let s = egui::Stroke::new(1.5, Color32::WHITE);
    p.rect_filled(egui::Rect::from_center_size(c - egui::vec2(0.0, 2.0), egui::vec2(5.0, 9.0)), 2.5, Color32::WHITE);
    let arc = (0..=8).map(|i| {
        let a = std::f32::consts::PI * i as f32 / 8.0;
        c + egui::vec2(5.0 * a.cos(), 5.0 * a.sin() - 1.0)
    });
    p.add(egui::Shape::line(arc.collect(), s));
    p.line_segment([c + egui::vec2(0.0, 4.0), c + egui::vec2(0.0, 7.0)], s);
}
