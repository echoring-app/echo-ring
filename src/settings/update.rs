//! The notice about a newer Echo Ring. This window asks at most once a day, and only if it is on.

use super::*;
use echo_ring::shareclient::NetError;
use echo_ring::update::{self, Version};
use serde::{Deserialize, Serialize};

const FILE: &str = "update.toml";
const DAY: u64 = 24 * 3600;

/// `update.toml`: what was found last.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// When GitHub answered, in seconds since 1970.
    checked: u64,
    latest: String,
    /// The version whose notice was closed.
    hidden: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Asked {
    No,
    Waiting,
    /// The answer to "Check now".
    Answered(bool),
}

pub(super) struct Update {
    kept: Kept,
    current: Version,
    asked: Asked,
    /// Once per window, even if it fails.
    tried: bool,
}

impl Update {
    pub fn load(dir: &Path) -> Self {
        // `--as-version 1.0.0` shows what an older Echo Ring would (for tests and pictures of the window).
        let as_version = arg("--as-version").and_then(|v| update::parse(&v));
        Self {
            kept: std::fs::read_to_string(dir.join(FILE)).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default(),
            current: as_version.unwrap_or_else(update::current),
            asked: Asked::No,
            // Tests and pictures don't go online.
            tried: cfg!(test) || (arg("--shot").is_some() && as_version.is_none()),
        }
    }

    fn save(&self, dir: &Path) {
        let tmp = dir.join("update.toml.part");
        if let Ok(t) = toml::to_string(&self.kept) {
            let _ = std::fs::write(&tmp, t).and_then(|_| std::fs::rename(&tmp, dir.join(FILE)));
        }
    }

    /// The newer version, if there is one.
    fn newer(&self) -> Option<Version> {
        update::parse(&self.kept.latest).filter(|v| *v > self.current)
    }

    fn due(&self, now: u64) -> bool {
        // A clock that was put back must not stop the check for years.
        !self.tried && (now >= self.kept.checked.saturating_add(DAY) || now < self.kept.checked)
    }

    fn answered(&mut self, r: Result<Version, NetError>, now: u64) {
        self.asked = Asked::Answered(r.is_ok());
        if let Ok(v) = r {
            self.kept.latest = update::text(v);
            self.kept.checked = now;
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl SettingsApp {
    /// Once a day, when the window is open and the setup is over.
    pub(super) fn update_check(&mut self, ctx: &egui::Context) {
        if self.cfg.general.check_updates && self.load_error.is_none() && self.wizard_step.is_none() && self.update.due(now()) {
            self.ask_for_update(ctx);
        }
    }

    fn ask_for_update(&mut self, ctx: &egui::Context) {
        if self.update.asked == Asked::Waiting {
            return;
        }
        self.update.tried = true;
        self.update.asked = Asked::Waiting;
        let (tx, ctx) = (self.share_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(ShareMsg::Latest(update::latest()));
            ctx.request_repaint();
        });
    }

    pub(super) fn update_answer(&mut self, r: Result<Version, NetError>) {
        self.update.answered(r, now());
        self.update.save(&self.config_dir());
    }

    /// A line above the page, until it is closed: then not again before the next version.
    pub(super) fn update_notice(&mut self, ui: &mut egui::Ui) {
        let Some(v) = self.update.newer().map(update::text) else { return };
        if !self.cfg.general.check_updates || self.update.kept.hidden == v || self.wizard_step.is_some() || self.tour_step.is_some() {
            return;
        }
        let c = pal();
        let mut close = false;
        egui::Panel::top("update")
            .exact_size(46.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(c.pick).inner_margin(egui::Margin::symmetric(22, 0)))
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.add(egui::Button::new(RichText::new("\u{2715}").color(c.ink)).frame(false)).on_hover_text(tr("Hide until the next version")).clicked();
                    ui.add_space(8.0);
                    if chip(ui, tr("Open the download page"), true, c.accent, 0.0).clicked() {
                        open_download_page();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let text = tr("Echo Ring {} is available.").replace("{}", &v);
                        ui.add(egui::Label::new(RichText::new(text).font(semibold(14.5)).color(c.ink)).truncate());
                    });
                });
            });
        if close {
            self.update.kept.hidden = v;
            self.update.save(&self.config_dir());
        }
    }

    /// Under the version number in Settings > General.
    pub(super) fn update_line(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let newer = self.update.newer().map(update::text);
            if ui.add_enabled(self.update.asked != Asked::Waiting, egui::Button::new(tr("Check for updates now"))).clicked() {
                self.ask_for_update(ui.ctx());
            }
            if newer.is_some() && ui.button(tr("Open the download page")).clicked() {
                open_download_page();
            }
            let text = match (self.update.asked, newer) {
                (Asked::Waiting, _) => tr("Checking...").to_string(),
                (Asked::Answered(false), _) => tr("GitHub cannot be reached. Try again later.").to_string(),
                (_, Some(v)) => tr("Echo Ring {} is available.").replace("{}", &v),
                (Asked::Answered(true), None) => tr("You have the latest version.").to_string(),
                (Asked::No, None) => return,
            };
            ui.label(RichText::new(text).weak());
        });
    }
}

fn open_download_page() {
    let _ = std::process::Command::new("explorer").arg(update::DOWNLOAD_PAGE).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(kept: Kept) -> Update {
        Update { kept, current: [1, 0, 2], asked: Asked::No, tried: false }
    }

    #[test]
    fn it_asks_once_a_day_and_once_per_window() {
        let now = 1_800_000_000;
        assert!(with(Kept::default()).due(now));
        assert!(!with(Kept { checked: now - DAY + 1, ..Default::default() }).due(now));
        assert!(with(Kept { checked: now - DAY, ..Default::default() }).due(now));
        assert!(with(Kept { checked: now + 5 * DAY, ..Default::default() }).due(now), "the clock was put back");
        assert!(with(Kept { checked: u64::MAX, ..Default::default() }).due(now));
        let mut u = with(Kept::default());
        u.tried = true;
        assert!(!u.due(now));
    }

    #[test]
    fn only_a_newer_version_is_shown_and_a_failure_changes_nothing() {
        for (latest, shown) in [("", false), ("1.0.1", false), ("1.0.2", false), ("1.0.3", true), ("1.0.10", true), ("nonsense", false)] {
            assert_eq!(with(Kept { latest: latest.into(), ..Default::default() }).newer().is_some(), shown, "{latest}");
        }
        let mut u = with(Kept::default());
        u.answered(Ok([1, 1, 0]), 50);
        assert_eq!((u.newer(), u.kept.checked), (Some([1, 1, 0]), 50));
        u.answered(Err(NetError::Offline), 90);
        assert_eq!((u.newer(), u.kept.checked), (Some([1, 1, 0]), 50));
        assert!(u.asked == Asked::Answered(false));
    }
}
