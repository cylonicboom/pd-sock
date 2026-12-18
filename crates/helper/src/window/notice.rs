//! The update notice: shown once after `current` changes somewhere other
//! than this window (`prefs.seen_current` remembers the last one told).

use super::{copy, Action, Item, State, View};
use crate::builds::short;

pub fn view(st: &State, id: &str) -> View {
    let lines = match st.entry(id) {
        Some(e) => vec![copy::current_build(&e.label, e.channel, short(&e.id))],
        None => vec![short(id).to_string()],
    };
    View {
        title: copy::NOTICE_TITLE.to_string(),
        lines,
        items: vec![Item::new(copy::OK, Action::Back)],
        ..Default::default()
    }
}
