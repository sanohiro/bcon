//! Read only XKB assignments. A kernel KEYMAP name is not an XKB layout.
use crate::config::KeyboardInputConfig;
use anyhow::{anyhow, Result};
use xkbcommon::xkb;

fn assignments(text: &str, cfg: &KeyboardInputConfig) -> Option<KeyboardInputConfig> {
    let mut result = cfg.clone();
    for line in text.lines() {
        let Some((key, value)) = line.split('#').next()?.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(value);
        if !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-,.:+".contains(&b))
        {
            continue;
        }
        let (env, dest) = match key.trim() {
            "XKBLAYOUT" => ("XKB_DEFAULT_LAYOUT", &mut result.xkb_layout),
            "XKBMODEL" => ("XKB_DEFAULT_MODEL", &mut result.xkb_model),
            "XKBVARIANT" => ("XKB_DEFAULT_VARIANT", &mut result.xkb_variant),
            "XKBOPTIONS" => ("XKB_DEFAULT_OPTIONS", &mut result.xkb_options),
            _ => continue,
        };
        if dest.is_empty() && std::env::var_os(env).is_none() {
            *dest = value.to_owned();
        }
    }
    (!result.xkb_layout.is_empty()).then_some(result)
}

/// Run the first closure on the font lookup worker. The second consumes
/// the result on the input thread, or builds locally if spawning failed.
pub fn prepare(cfg: &KeyboardInputConfig) -> (
    impl FnOnce() + Send + '_,
    impl FnOnce() -> Result<xkb::Keymap> + '_,
) {
    struct OwnedKeymap(xkb::Keymap);
    // SAFETY: keymap() creates a private context, drops its context handle
    // and returns the sole reference to the immutable map. No state, clone
    // or other user of the non-atomic reference counts crosses the channel.
    unsafe impl Send for OwnedKeymap {}

    // Device enumeration may fail without ever requesting the keymap.
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let compile = move || {
        crate::latency::startup_mark("xkb_start");
        let map = keymap(cfg);
        crate::latency::startup_mark("xkb_ready");
        let _ = tx.send(map.map(OwnedKeymap));
    };
    let receive = move || match rx.recv() {
        Ok(result) => result.map(|map| map.0),
        Err(_) => keymap(cfg),
    };
    (compile, receive)
}

/// Text produced by a key. xkbcommon's own wrapper has a 64-byte buffer and
/// reads past its end when a custom layout assigns longer text to one key.
pub fn key_utf8(state: &xkb::State, key: xkb::Keycode) -> String {
    // SAFETY: the state is live and the length is that of the buffer.
    let get = |buf: &mut [u8]| unsafe {
        xkb::ffi::xkb_state_key_get_utf8(state.get_raw_ptr(), key.into(), buf.as_mut_ptr().cast(), buf.len())
    }.max(0) as usize;
    let mut buf = [0; 64];
    let len = get(&mut buf);
    if len < buf.len() { return String::from_utf8_lossy(&buf[..len]).into_owned(); }
    let mut buf = vec![0; len + 1];
    get(&mut buf);
    String::from_utf8_lossy(&buf[..len]).into_owned()
}

fn keymap(cfg: &KeyboardInputConfig) -> Result<xkb::Keymap> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let build = |c: &KeyboardInputConfig| {
        // The XKB bindings convert these names to C strings.
        if [&c.xkb_model, &c.xkb_layout, &c.xkb_variant, &c.xkb_options]
            .iter().any(|s| s.contains('\0'))
        {
            return None;
        }
        xkb::Keymap::new_from_names(
            &context,
            "",
            &c.xkb_model,
            &c.xkb_layout,
            &c.xkb_variant,
            (!c.xkb_options.is_empty()).then(|| c.xkb_options.clone()),
            xkb::COMPILE_NO_FLAGS,
        )
    };
    let system_map = |settings: &KeyboardInputConfig| {
        for path in ["/etc/default/keyboard", "/etc/vconsole.conf"] {
            if let Some(system) = crate::utils::trusted_text(std::path::Path::new(path), true)
                .and_then(|text| assignments(&text, settings))
            {
                if let Some(keymap) = build(&system) {
                    log::info!("Using XKB layout {} from {path}", system.xkb_layout);
                    return Some(keymap);
                }
                log::warn!("Cannot compile XKB settings from {path}");
            }
        }
        None
    };
    if cfg.xkb_layout.is_empty() && std::env::var_os("XKB_DEFAULT_LAYOUT").is_none() {
        if let Some(map) = system_map(cfg) {
            return Ok(map);
        }
    }
    if let Some(map) = build(cfg) {
        return Ok(map);
    }
    // Discard overrides together. A variant for the rejected layout can
    // also invalidate the system layout. Keep kernel input as the last resort.
    log::warn!("Cannot compile configured XKB settings, trying system layout");
    let defaults = KeyboardInputConfig::default();
    system_map(&defaults).or_else(|| build(&defaults)).ok_or_else(|| {
        anyhow!(
            "Failed to create XKB keymap for layout {:?}",
            cfg.xkb_layout
        )
    })
}

#[test]
fn a_key_can_produce_long_text() {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    for count in [1, 63, 64, 200] {
        let source = format!(r#"xkb_keymap {{
            xkb_keycodes {{ <K> = 10; }};
            xkb_types {{ include "basic" }};
            xkb_compat {{ include "basic" }};
            xkb_symbols {{ key <K> {{ [ {{ {} }} ] }}; }};
        }};"#, vec!["a"; count].join(", "));
        let map = xkb::Keymap::new_from_string(&context, source,
            xkb::KEYMAP_FORMAT_TEXT_V1, xkb::COMPILE_NO_FLAGS).unwrap();
        assert_eq!(key_utf8(&xkb::State::new(&map), xkb::Keycode::new(10)), "a".repeat(count));
    }
}

#[test]
fn accepts_literal_assignments_only() {
    let cfg = KeyboardInputConfig {
        xkb_options: "compose:ralt".into(),
        ..Default::default()
    };
    assert!(assignments("KEYMAP=de\nXKBLAYOUT=$(echo us)", &cfg).is_none());
    if std::env::var_os("XKB_DEFAULT_LAYOUT").is_none() {
        let merged =
            assignments("XKBLAYOUT='de,jp' # local\nXKBOPTIONS=ctrl:nocaps", &cfg).unwrap();
        assert_eq!(merged.xkb_layout, "de,jp");
        assert_eq!(merged.xkb_options, "compose:ralt");
    }
}

#[test]
fn prepared_keymap_keeps_layout_with_or_without_worker() {
    let cfg = KeyboardInputConfig {
        xkb_layout: "us".into(),
        xkb_variant: "dvorak".into(),
        ..Default::default()
    };
    for worker in [true, false] {
        let (compile, receive) = prepare(&cfg);
        if worker {
            std::thread::scope(|scope| scope.spawn(compile).join().unwrap());
        } else {
            drop(compile);
        }
        let map = receive().unwrap();
        let state = xkb::State::new(&map);
        drop(map);
        // Physical Q produces an apostrophe on US Dvorak.
        assert_eq!(state.key_get_utf8(xkb::Keycode::new(16 + 8)), "'");
    }
}

#[test]
fn failed_device_open_can_discard_the_keymap() {
    let cfg = KeyboardInputConfig::default();
    let (compile, receive) = prepare(&cfg);
    drop(receive);
    compile();
}

#[test]
fn invalid_xkb_name_does_not_panic_on_the_input_thread() {
    let cfg = KeyboardInputConfig {
        xkb_layout: "us\0invalid".into(),
        ..Default::default()
    };
    // The host may or may not supply a usable system layout.
    let _ = keymap(&cfg);
}
