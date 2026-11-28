use std::path::PathBuf;

use shortcut_core::{HostSideEffect, LauncherSession, PluginRegistry, ScriptPlugin};

#[test]
fn utilities_script_plugin_end_to_end() {
    let plugin_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins/utilities");
    let plugin = ScriptPlugin::from_dir(&plugin_dir).expect("load utilities manifest");

    let mut registry = PluginRegistry::new(PathBuf::from("/tmp/shortcut-script-test"));
    registry.register(plugin);

    let mut session = LauncherSession::new(registry);

    // 1. Live Base64 Encode inline argument flow via leader key + Space
    session.set_input("b64".into());
    assert!(session.exact_leader_match().is_some());
    assert!(session.try_enter_args_with_space());

    session.set_input("hello gpui".into());
    let preview = session.live_preview().expect("live base64 preview");
    assert!(preview.ready);
    assert_eq!(preview.detail, "aGVsbG8gZ3B1aQ==");

    let effects = session.submit();
    assert_eq!(
        effects,
        vec![
            HostSideEffect::CopyToClipboard("aGVsbG8gZ3B1aQ==".into()),
            HostSideEffect::ShowHud("Copied Base64".into()),
            HostSideEffect::HideWindow,
        ]
    );

    // 2. Base64 Decode handles missing padding cleanly
    session.set_input("b64d".into());
    assert!(session.try_enter_args_with_space());
    session.set_input("aGVsbG8gZ3B1aQ".into());
    let dec_preview = session.live_preview().expect("live base64 decode preview");
    assert!(dec_preview.ready);
    assert_eq!(dec_preview.detail, "hello gpui");

    // 3. URL Encode & auto-decode
    session.reset();
    session.set_input("url".into());
    assert!(session.try_enter_args_with_space());
    session.set_input("hello world!".into());
    assert_eq!(
        session.live_preview().unwrap().detail,
        "hello%20world%21"
    );
    session.set_input("hello%20world%21".into());
    assert_eq!(session.live_preview().unwrap().detail, "hello world!");

    // 4. SHA-256 live digest
    session.reset();
    session.set_input("sha".into());
    assert!(session.try_enter_args_with_space());
    session.set_input("hello".into());
    assert_eq!(
        session.live_preview().unwrap().detail,
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );

    // 5. Time & Epoch ListView + DetailView via Action Panel
    session.reset();
    session.set_input("now".into());
    assert!(session.submit().is_empty());
    assert_eq!(session.view_depth(), 1);
    assert_eq!(session.current_view().unwrap().filtered_items().len(), 5);

    assert!(session.toggle_action_panel());
    session.move_selection(1); // "Inspect Details"
    assert!(session.submit().is_empty());
    assert_eq!(session.view_depth(), 2);

    // Esc pops Detail -> List -> Root -> HideWindow
    assert!(session.handle_escape().is_empty());
    assert_eq!(session.view_depth(), 1);
    assert!(session.handle_escape().is_empty());
    assert_eq!(session.view_depth(), 0);
}
