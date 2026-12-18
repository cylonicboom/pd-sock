//! Sign in by code, the way the game does it: the helper asks auth for a
//! code, the player types it on any browser (a phone), and the ticket and
//! pass land where pd reads them. The window starts `code::login` and
//! follows signin.json. After "Fojo launcher: screens, states and calls"
//! section 4. Signing out is not here: the page lists it as open.

use super::{copy, Action, Item, State, View};

/// "0110/1001" -> rows of modules.
fn qr(rows: &str) -> Option<Vec<Vec<bool>>> {
    let grid: Vec<Vec<bool>> = rows
        .split('/')
        .map(|r| r.bytes().map(|b| b == b'1').collect())
        .collect();
    (!grid.is_empty()
        && grid
            .iter()
            .all(|r| r.len() == grid[0].len() && !r.is_empty()))
    .then_some(grid)
}

pub fn view(st: &State) -> View {
    let title = copy::SIGN_IN_TITLE.to_string();
    let back = Item::new(copy::BACK, Action::Back);
    if st.store.load_account().auth.is_none() {
        return View {
            title,
            lines: vec![copy::NO_AUTH.to_string()],
            items: vec![back],
            ..Default::default()
        };
    }
    let status = st.signin.as_ref().and_then(|s| s.status.clone());
    let state = status
        .as_ref()
        .map_or_else(|| "starting".to_string(), |s| s.state.clone());
    match (state.as_str(), status) {
        ("waiting", Some(s)) => {
            let left = (s.expires_unix - chrono::Utc::now().timestamp()).max(0);
            View {
                title,
                lines: vec![
                    copy::SIGN_IN_HOW.to_string(),
                    copy::sign_in_url(&s.url),
                    copy::good_for(left / 60, left % 60),
                ],
                big: Some(s.code.clone()),
                qr: qr(&s.qr),
                items: vec![
                    Item::new(copy::OPEN_BROWSER, Action::OpenUrl(s.open.clone()))
                        .enabled(!s.open.is_empty()),
                    Item::new(copy::CANCEL, Action::Back),
                ],
            }
        }
        ("done", Some(s)) => View {
            title,
            lines: vec![copy::sign_in_done(&s.note)],
            items: vec![back],
            ..Default::default()
        },
        ("failed", Some(s)) => View {
            title,
            lines: vec![copy::sign_in_failed(&s.note)],
            items: vec![Item::new(copy::TRY_AGAIN, Action::StartSignIn), back],
            ..Default::default()
        },
        _ => View {
            title,
            lines: vec![copy::SIGN_IN_ASKING.to_string()],
            items: vec![Item::new(copy::CANCEL, Action::Back)],
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn qr_rows() {
        assert_eq!(
            super::qr("10/01"),
            Some(vec![vec![true, false], vec![false, true]])
        );
        assert_eq!(super::qr("10/0"), None);
        assert_eq!(super::qr(""), None);
    }
}
