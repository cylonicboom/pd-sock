//! Builds, behind the advanced switch (ruled Dec 17): every stored build,
//! what's current and pinned, and the store's actions. After "Fojo
//! launcher: screens, states and calls" section 5. Fetching waits for a
//! published channel index; clean up never takes pinned or current.

use super::{copy, Action, Item, Screen, State, View};
use crate::builds::{short, Entry};

fn tags(e: &Entry) -> String {
    let mut t = String::new();
    if e.current {
        t.push_str(" · ");
        t.push_str(copy::CURRENT_TAG);
    }
    if e.pinned {
        t.push_str(" · ");
        t.push_str(copy::PINNED_TAG);
    }
    t
}

pub fn list(st: &State) -> View {
    let mut lines = Vec::new();
    if st.entries.is_empty() {
        lines.push(copy::BUILDS_EMPTY.to_string());
    }
    let mut items: Vec<Item> = st
        .entries
        .iter()
        .map(|e| {
            Item::new(
                copy::build_row(&e.label, e.channel),
                Action::Go(Screen::Build(e.id.clone())),
            )
            .detail(copy::build_detail(
                short(&e.id),
                &e.platform,
                &e.size,
                &tags(e),
            ))
        })
        .collect();
    for t in &st.dev {
        items.push(
            Item::new(&t.label, Action::Back)
                .detail(format!("{} · {}", copy::DEV_TREE, t.path))
                .enabled(false),
        );
    }
    items.push(
        Item::new(copy::FETCH, Action::Back)
            .detail(copy::FETCH_NO_INDEX)
            .enabled(false),
    );
    items.push(Item::new(copy::CLEAN_UP, Action::Go(Screen::CleanUp)).enabled(!st.busy()));
    items.push(Item::new(copy::BACK, Action::Back));
    View {
        title: copy::BUILDS_TITLE.to_string(),
        lines,
        items,
        ..Default::default()
    }
}

pub fn one(st: &State, id: &str) -> View {
    let Some(e) = st.entry(id) else {
        // gone since the list was drawn
        return View {
            title: short(id).to_string(),
            lines: vec![],
            items: vec![Item::new(copy::BACK, Action::Back)],
            ..Default::default()
        };
    };
    let lines = vec![
        e.id.clone(),
        copy::build_detail(e.channel, &e.platform, &e.size, &tags(e)),
    ];
    let current = if e.current {
        Item::new(copy::MAKE_CURRENT, Action::Back)
            .detail(copy::IS_CURRENT)
            .enabled(false)
    } else {
        Item::new(copy::MAKE_CURRENT, Action::MakeCurrent(e.id.clone()))
    };
    let pin = if e.pinned {
        Item::new(copy::UNPIN, Action::Unpin(e.id.clone()))
    } else {
        Item::new(copy::PIN, Action::Pin(e.id.clone()))
    };
    View {
        title: e.label.clone(),
        lines,
        items: vec![
            current,
            pin,
            Item::new(copy::CHECK, Action::Check(e.id.clone())).enabled(!st.busy()),
            Item::new(copy::BACK, Action::Back),
        ],
        ..Default::default()
    }
}

/// What clean up would take, before it takes it.
pub fn clean_up(st: &State) -> View {
    let going: Vec<&Entry> = st
        .entries
        .iter()
        .filter(|e| !e.pinned && !e.current)
        .collect();
    let mut lines: Vec<String> = going
        .iter()
        .map(|e| copy::would_remove(&e.label, short(&e.id)))
        .collect();
    if lines.is_empty() {
        lines.push(copy::CLEAN_UP_NOTHING.to_string());
    } else {
        lines.push(copy::CLEAN_UP_KEEPS.to_string());
    }
    View {
        title: copy::CLEAN_UP_TITLE.to_string(),
        lines,
        items: vec![
            Item::new(copy::CLEAN_UP_GO, Action::CleanUp).enabled(!going.is_empty() && !st.busy()),
            Item::new(copy::BACK, Action::Back),
        ],
        ..Default::default()
    }
}
