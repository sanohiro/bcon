//! Local XKB text composition when an IME does not own the key stream.
use xkbcommon::xkb::{self, compose, keysyms};

#[derive(Default)]
pub struct Compose {
    state: std::cell::OnceCell<Option<compose::State>>,
    active: bool,
}

impl Compose {
    pub fn reset(&mut self) {
        if let Some(Some(state)) = self.state.get_mut() {
            state.reset();
        }
        self.active = false;
    }

    fn initialize() -> Option<compose::State> {
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .filter_map(std::env::var_os)
            .find(|value| !value.is_empty())
            .unwrap_or_else(|| "C.UTF-8".into());
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let table = compose::Table::new_from_locale(&context, &locale, compose::COMPILE_NO_FLAGS)
            .or_else(|_| {
                compose::Table::new_from_locale(
                    &context,
                    "C.UTF-8".as_ref(),
                    compose::COMPILE_NO_FLAGS,
                )
            })
            .ok()?;
        Some(compose::State::new(&table, compose::STATE_NO_FLAGS))
    }

    /// None forwards the physical key. Empty text consumes a prefix.
    pub fn feed(&mut self, sym: u32, repeat: bool) -> Option<String> {
        if !self.active
            && !matches!(sym, keysyms::KEY_Multi_key |
            keysyms::KEY_dead_grave..=keysyms::KEY_dead_currency |
            0xfe80..=0xfe8d | 0xfe90..=0xfe93)
        {
            return None;
        }
        if repeat {
            return Some(String::new());
        }
        self.state.get_or_init(Self::initialize);
        let state = self.state.get_mut()?.as_mut()?;
        if state.feed(xkb::Keysym::new(sym)) == compose::FeedResult::Ignored {
            return None;
        }
        match state.status() {
            compose::Status::Nothing => {
                self.active = false;
                None
            }
            compose::Status::Composing => {
                self.active = true;
                Some(String::new())
            }
            compose::Status::Cancelled => {
                self.reset();
                Some(String::new())
            }
            compose::Status::Composed => {
                let text = state.utf8().unwrap_or_default();
                self.reset();
                Some(text)
            }
        }
    }
}

#[test]
fn compose_consumes_prefixes_and_resets_on_focus_loss() {
    use keysyms::*;
    let mut compose = Compose::default();
    assert_eq!(compose.feed(KEY_e, false), None);
    assert!(compose.state.get().is_none());
    assert_eq!(compose.feed(KEY_dead_acute, false).as_deref(), Some(""));
    assert_eq!(compose.feed(KEY_e, false).as_deref(), Some("é"));
    compose.feed(KEY_Multi_key, false);
    compose.feed(KEY_o, false);
    assert_eq!(compose.feed(KEY_e, false).as_deref(), Some("œ"));
    compose.feed(KEY_dead_acute, false);
    compose.reset();
    assert_eq!(compose.feed(KEY_e, false), None);
}
