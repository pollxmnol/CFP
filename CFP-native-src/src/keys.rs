//! Editable keyboard shortcuts.

use slint::{ModelRc, SharedString, VecModel};

use crate::app::App;

/// (translation key, default shortcut); the position is the action's number.
pub const ACTIONS: [(&str, &str); 14] = [
    ("k-flip", "f"), ("k-undo", "u"), ("k-hint", "h"), ("k-coach", "c"), ("k-focus", "z"), ("k-help", "?"), ("k-new", "n"),
    ("k-analysis", "a"), ("k-sound", "m"), ("k-puzzle", "p"), ("k-fen", "k"), ("k-pgn", "s"), ("k-arrows", "r"), ("k-theme", "t"),
];

impl App {
    fn key_of(&self, i: usize) -> String {
        self.st.ui.keys.get(ACTIONS[i].0).cloned().unwrap_or_else(|| ACTIONS[i].1.to_string())
    }

    pub fn focus_key(&self) -> String {
        self.key_of(4).to_uppercase()
    }

    /// The action bound to a typed text, or -1.
    pub fn action_of(&self, text: &str) -> i32 {
        let t = text.to_lowercase();
        (0..ACTIONS.len()).find(|i| !t.is_empty() && self.key_of(*i) == t).map(|i| i as i32).unwrap_or(-1)
    }

    /// Bind a printable key; whoever had it before loses it. Anything else cancels.
    pub fn assign_key(&mut self, action: i32, text: &str) {
        let Some((name, _)) = ACTIONS.get(action as usize) else { return };
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            if c.is_alphanumeric() || c.is_ascii_punctuation() {
                let key = c.to_lowercase().to_string();
                for i in 0..ACTIONS.len() {
                    if self.key_of(i) == key {
                        self.st.ui.keys.insert(ACTIONS[i].0.to_string(), String::new());
                    }
                }
                self.st.ui.keys.insert(name.to_string(), key);
                self.save_settings();
            }
        }
        self.refresh();
    }

    pub fn reset_keys(&mut self) {
        self.st.ui.keys.clear();
        self.save_settings();
        self.refresh();
    }

    pub fn key_rows(&self) -> ModelRc<SharedString> {
        let rows: Vec<SharedString> = (0..ACTIONS.len())
            .map(|i| {
                let k = self.key_of(i);
                format!("{}   [ {} ]", self.x(ACTIONS[i].0), if k.is_empty() { "—".into() } else { k.to_uppercase() }).into()
            })
            .collect();
        ModelRc::new(VecModel::from(rows))
    }

    pub fn key_help(&self) -> String {
        let list: Vec<String> = (0..ACTIONS.len()).filter(|i| !self.key_of(*i).is_empty()).map(|i| format!("{} {}", self.key_of(i).to_uppercase(), self.x(ACTIONS[i].0))).collect();
        format!("← → Home End · {}", list.join(" · "))
    }
}
