//! Upvotes on what other people published. There are no accounts: this PC keeps a secret that is
//! never sent, and shows the service a different code for each item, so votes can't be linked.

use super::*;
use echo_ring::share;
use echo_ring::shareclient::{self, NetError};
use serde::{Deserialize, Serialize};

const FILE: &str = "votes.toml";

/// `votes.toml`, made at the first vote.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Votes {
    secret: String,
    /// The ids that have a vote from this PC.
    up: Vec<String>,
}

impl Votes {
    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(FILE)).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    fn save(&self, dir: &Path) -> Result<(), echo_ring::Error> {
        let tmp = dir.join("votes.toml.part");
        std::fs::write(&tmp, toml::to_string(self).map_err(|e| e.to_string())?)?;
        std::fs::rename(&tmp, dir.join(FILE))?;
        Ok(())
    }

    pub fn has(&self, id: &str) -> bool {
        self.up.iter().any(|x| x == id)
    }

    fn set(&mut self, id: &str, on: bool) {
        self.up.retain(|x| x != id);
        if on {
            self.up.push(id.to_string());
        }
    }

    /// The code to vote on `id` with, the same every time. None if it can't be kept.
    fn code(&mut self, id: &str, dir: &Path) -> Option<String> {
        if share::vote_code(&self.secret, id).is_none() {
            self.secret = share::new_vote_secret().ok()?;
            self.save(dir).ok()?;
        }
        share::vote_code(&self.secret, id)
    }
}

impl SettingsApp {
    /// Add the vote of this PC, or take it back.
    pub(super) fn vote(&mut self, ctx: &egui::Context, id: String) {
        let Some(server) = shareclient::server() else { return };
        if self.voting.is_some() {
            return;
        }
        let dir = self.config_dir();
        let Some(code) = self.votes.code(&id, &dir) else {
            return self.note(tr("Your vote could not be saved on this PC.").to_string());
        };
        let on = !self.votes.has(&id);
        self.voting = Some(id.clone());
        let (tx, ctx) = (self.share_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = shareclient::vote(&server, &id, &code, on);
            let _ = tx.send(ShareMsg::Voted(id, on, r));
            ctx.request_repaint();
        });
    }

    /// The new number of votes, if the service took it.
    pub(super) fn voted(&mut self, id: &str, on: bool, r: Result<u32, NetError>) -> Option<u32> {
        self.voting = None;
        match r {
            Ok(n) => {
                self.votes.set(id, on);
                let _ = self.votes.save(&self.config_dir());
                Some(n)
            }
            Err(e) => {
                let text = match e {
                    NetError::AlreadyVoted => tr("Someone on your internet connection already upvoted this today.").to_string(),
                    NetError::DailyLimit => tr("That is a lot of votes for one day. Try again tomorrow.").to_string(),
                    NetError::Gone => tr("This is no longer online.").to_string(),
                    e => links::net_text(e),
                };
                self.note(text);
                None
            }
        }
    }

    /// An arrow over the number of votes. Filled when this PC has voted.
    pub(super) fn vote_button(&self, ui: &mut egui::Ui, at: egui::Rect, id: &str, votes: u32) -> bool {
        let c = pal();
        let on = self.votes.has(id);
        let r = ui.interact(at, ui.scope_id().with(("vote", id)), egui::Sense::click()).on_hover_text(if on { tr("Take back your upvote") } else { tr("Upvote") });
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, format!("{}: {votes}", tr("Upvote"))));
        let hot = r.hovered() || r.has_focus();
        let p = ui.painter();
        p.rect(at, 9.0, if on { c.accent } else { c.bg }, egui::Stroke::new(1.0, if on || hot { c.accent } else { c.edge }), egui::StrokeKind::Inside);
        let ink = if on { Color32::WHITE } else if hot { c.link } else { c.ink };
        let v = |x: f32, y: f32| at.center() + egui::vec2(x, y);
        if self.voting.as_deref() == Some(id) {
            ui.put(egui::Rect::from_center_size(v(0.0, -8.0), egui::vec2(14.0, 14.0)), egui::Spinner::new().size(14.0).color(ink));
        } else {
            p.add(egui::Shape::convex_polygon(vec![v(-7.0, -4.0), v(0.0, -13.0), v(7.0, -4.0)], ink, egui::Stroke::NONE));
        }
        let text = if votes < 10_000 { votes.to_string() } else { format!("{}k", votes / 1000) };
        ui.painter().text(v(0.0, 9.0), egui::Align2::CENTER_CENTER, text, semibold(13.5), ink);
        r.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn votes_are_kept_and_codes_differ() {
        let dir = std::env::temp_dir().join(format!("echo-ring-votes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut v = Votes::load(&dir);
        let (a, b) = (v.code("a", &dir).unwrap(), v.code("b", &dir).unwrap());
        assert!(a != b && !a.contains(&v.secret) && a.len() == 43);
        v.set("a", true);
        v.set("a", true);
        v.save(&dir).unwrap();
        let mut again = Votes::load(&dir);
        assert!(again.has("a") && !again.has("b") && again.up.len() == 1);
        assert_eq!(again.code("a", &dir).unwrap(), a);
        again.set("a", false);
        assert!(!again.has("a"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
