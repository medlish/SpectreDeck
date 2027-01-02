//! Keys of the computer's keyboard.
use super::*;

/// All of them, as Preferences shows them.
pub(super) const KEYS: [(&str, &str); 14] = [
    ("1  2  3  4", "Play or pause this deck"),
    ("SHIFT + 1  2  3  4", "Load the selected track on this deck"),
    ("SHIFT + ←  →", "Load it on the left or the right deck"),
    ("Enter", "Load it on a deck that is free, or open the playlist"),
    ("Space", "Large browser on or off"),
    ("Ctrl F", "Search"),
    ("↑  ↓", "Through the tracks or the playlists"),
    ("←", "From the tracks to the playlists"),
    ("Ctrl A", "Select all tracks"),
    ("Ctrl or SHIFT + click", "Select several tracks"),
    ("F2", "Rename your playlist"),
    ("Delete", "Take tracks out of your playlist"),
    ("Ctrl Z", "Undo in your library, and automatic hot cues"),
    ("Ctrl +  −  0", "Size of everything"),
];

impl App {
    pub(super) fn hotkeys(&mut self, ctx: &Context, v: &View) {
        // Where something is asked or set, keys belong to that.
        if self.closing || self.stopping { return; }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) { self.find = true; }
        if self.show_settings || self.rules.is_some() || ctx.memory(|m| m.focused().is_some()) { return; }
        if ctx.input(|i| i.key_pressed(Key::Space) && i.modifiers.is_none()) { self.wide = !self.wide; }
        // By their place on the keyboard: with SHIFT, or on a French one, they are no digits.
        let decks: Vec<(usize, bool)> = ctx.input(|i| i.events.iter().filter_map(|e| match e {
            Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } if !modifiers.command && !modifiers.alt && !matches!(key, Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End | Key::PageUp | Key::PageDown) =>
                [Key::Num1, Key::Num2, Key::Num3, Key::Num4].iter().position(|k| *k == physical_key.unwrap_or(*key)).map(|d| (d, modifiers.shift)),
            _ => None,
        }).collect());
        for (d, load) in decks {
            if d > 1 && !self.set.four_decks { continue; }
            if load { self.load(d); } else if v.tracks[d].is_some() { self.act(Action::Play(d)); }
        }
    }
}
