use super::*;

const ME: Id = Id(77);

fn now<'a>(rencord: &'a Rencord, prefs: &'a LocalPrefs, voice: &'a VoicePrefs, last: &'a HashMap<Option<Id>, Id>, searches: &'a [(Id, Vec<String>)]) -> Now<'a> {
    Now { rencord, prefs, voice, me: Some(ME), last_channel: last, searches }
}

/// The changes `found` makes to a fresh RustCord.
fn fresh(found: &Found) -> Vec<Change> {
    changes(found, &now(&Rencord::load(None), &LocalPrefs::default(), &VoicePrefs::default(), &HashMap::new(), &[]))
}

fn stores(v: Value) -> Found {
    Found { stores: v.as_object().unwrap().clone().into_iter().collect(), ..Default::default() }
}

fn edit<'a>(changes: &'a [Change], what: &str) -> &'a Change {
    changes.iter().find(|c| c.what == what).unwrap_or_else(|| panic!("no {what} in {:?}", changes.iter().map(|c| &c.what).collect::<Vec<_>>()))
}

fn plugins(v: Value) -> Found {
    Found { plugins: vencord::read(&json!({ "plugins": v }).to_string()).unwrap(), ..Default::default() }
}

#[test]
fn only_what_differs_is_listed() {
    let rencord = Rencord::load(None);
    let on: HashMap<&str, bool> = rencord.entries().iter().map(|e| (e.meta.id, e.enabled)).collect();
    let same = plugins(json!({ "MemberCount": { "enabled": on["MemberCount"] }, "Translate": { "enabled": on["Translate"], "receivedOutput": "en" } }));
    assert!(fresh(&same).iter().all(|c| c.what != "MemberCount"));
    let other = fresh(&plugins(json!({ "MemberCount": { "enabled": !on["MemberCount"] }, "Translate": { "enabled": on["Translate"], "receivedOutput": "de" } })));
    assert_eq!(edit(&other, "MemberCount").edit, Edit::Plugin("MemberCount", !on["MemberCount"]));
    assert!(other.iter().any(|c| c.edit == Edit::Setting("Translate", "target".into(), Some(SettingValue::Text("de".into())))));
    assert!(other.iter().all(|c| c.group == Group::Plugins && c.on));
}

#[test]
fn pinned_chats_are_added_never_dropped() {
    let ours = r#"{"77":[{"id":"a","name":"Mine","collapsed":true,"channels":["1","2","9"]}]}"#;
    let theirs = r#"{"77":[{"id":"a","name":"Old name","collapsed":false,"channels":["2","1"]},{"id":"b","name":"More","channels":["3","9"]}]}"#;
    let merged: Value = serde_json::from_str(&merge_pins(ours, theirs).unwrap()).unwrap();
    assert_eq!(merged, json!({"77":[{"id":"a","name":"Mine","collapsed":true,"channels":["1","2","9"]},{"id":"b","name":"More","channels":["3"]}]}), "yours stay as they are, a chat is pinned once");
    // All there already: no change. (The user's own case: 10 pinned here, 6 of them there.)
    assert_eq!(merge_pins(ours, r#"{"77":[{"id":"a","channels":["1"]}]}"#), None);
    assert_eq!(merge_pins(ours, r#"{"77":[]}"#), None);
    for broken in ["", "nonsense", "[]", r#"{"77":[{"id":"a"}]}"#] {
        assert_eq!(merge_pins(ours, broken), None, "{broken:?} never touches yours");
    }
    assert_eq!(merge_pins("nonsense", theirs), None, "nor is what can't be read here written over");
    assert_eq!(serde_json::from_str::<Value>(&merge_pins("", theirs).unwrap()).unwrap()["77"][1]["channels"], json!(["3", "9"]));
}

#[test]
fn volumes_sound_as_loud_as_they_did() {
    let found = stores(json!({ "MediaEngineStore": {
        "default": { "localVolumes": { "5": 116.47528076171875, "6": 100, "7": 14.35872943746294, "8": 0, "x": 50, "9": "loud" }, "localMutes": { "5": true, "6": false }, "outputVolume": 100, "modeOptions": { "threshold": -60, "autoThreshold": false } },
        "stream": { "localVolumes": { "5": 18 } },
    }}));
    let mut mine = VoicePrefs::default();
    mine.user_volumes = HashMap::from([(7, 50.0), (1, 30.0)]);
    mine.local_mutes = HashSet::from([4]);
    let (rencord, prefs, last) = (Rencord::load(None), LocalPrefs::default(), HashMap::new());
    let got = changes(&found, &now(&rencord, &prefs, &mine, &last, &[]));
    let volumes = edit(&got, "User Volume");
    assert_eq!(volumes.edit, Edit::Voice("user_volumes", json!({ "1": 30.0, "5": 122.0, "7": 50.0, "8": 0.0 })), "added to yours; 100 % and nonsense left out");
    assert_eq!(volumes.then, "2 people", "7 is at 50 % in both");
    assert_eq!(edit(&got, "Stream Volume").edit, Edit::Voice("stream_volumes", json!({ "5": 54.0 })));
    let Edit::Voice("local_mutes", muted) = &edit(&got, "Muted for you").edit else { panic!() };
    assert_eq!(serde_json::from_value::<HashSet<u64>>(muted.clone()).unwrap(), HashSet::from([4, 5]));
    assert_eq!((edit(&got, "Input Sensitivity").now.as_str(), edit(&got, "Input Sensitivity").then.as_str()), ("Automatic", "-60 dB"));
    // Each is something voice.json takes.
    for c in &got {
        if let Edit::Voice(key, value) = &c.edit {
            with_field(&mine, key, value).unwrap_or_else(|e| panic!("{e}"));
        }
    }
}

/// Discord's settings as a new install has them, with everything moved.
#[test]
fn every_setting_lands_in_a_field_that_takes_it() {
    let prefs = LocalPrefs::default();
    let known = serde_json::to_value(&prefs).unwrap();
    for (store, field, key, what, default, read) in fields() {
        assert!(known.get(key).is_some(), "prefs.json has no {key}");
        let asis = read(&default);
        let other = [json!(!default.as_bool().unwrap_or(false)), json!("dot"), json!("NEVER"), json!("ALL_CHANNELS"), json!("reduce"), json!(20), json!(0.5), json!(5000)];
        let moved = other.iter().filter(|v| **v != default).filter_map(|v| Some((v, read(v)?))).find(|(_, v)| Some(v) != asis.as_ref()).unwrap_or_else(|| panic!("{what}: nothing it takes"));
        with_field(&prefs, key, &moved.1).unwrap_or_else(|e| panic!("{what}: {e}"));
        let state = json!({ field: moved.0 });
        let found = match store {
            "" => Found { app: state, ..Default::default() },
            "StreamerModeStore" => stores(json!({ store: { "_state": { ME.to_string(): state } } })),
            _ => stores(json!({ store: { "_state": state } })),
        };
        let got = fresh(&found);
        if !equal(&moved.1, &known[key]) {
            assert_eq!(edit(&got, crate::i18n::tr(what)).edit, Edit::Pref(key, moved.1.clone()), "{what}");
        }
    }
}

#[test]
fn a_setting_left_at_its_default_is_no_choice() {
    let mut prefs = LocalPrefs::default();
    prefs.chat_font_size = 20.0;
    prefs.sidebar_width = 300.0;
    let found = stores(json!({
        "AccessibilityStore": { "_state": { "fontSize": 16, "saturation": 1, "roleStyle": "username", "messageGroupSpacing": null, "prefersReducedMotion": "auto" } },
        "notifications": { "_state": { "desktopType": "ALL", "taskbarFlash": true, "disabledSounds": [] } },
        "resizable-sidebar-width-2": 375,
        "ThemeStore": { "_state": { "theme": "darker" } },
        "MediaEngineStore": { "default": { "outputVolume": 100, "inputVolume": 100, "modeOptions": { "threshold": -60, "autoThreshold": true } } },
    }));
    let (rencord, voice, last) = (Rencord::load(None), VoicePrefs::default(), HashMap::new());
    let got = changes(&found, &now(&rencord, &prefs, &voice, &last, &[]));
    assert!(got.is_empty(), "{got:?}");
}

#[test]
fn the_rest_of_discords_settings() {
    let found = stores(json!({
        "resizable-sidebar-width-2": 359,
        "UnsyncedUserSettingsStore": { "_state": { "expressionPickerWidth": "max" } },
        "ThemeStore": { "_state": { "theme": "midnight" } },
        "notifications": { "_state": { "disabledSounds": ["user_join", "mute"] } },
        "SelectedChannelStore": { "mostRecentSelectedTextChannelIds": { "10": "11", "20": "21", "null": "5", "30": null } },
        "SearchStore": { "history": { "10": ["cats", "dogs"], "50": [" "] } },
    }));
    let mut prefs = LocalPrefs::default();
    prefs.muted_cues = vec!["mute".into()];
    let last = HashMap::from([(Some(Id(20)), Id(99)), (None, Id(1))]);
    let searches = [(Id(10), vec!["dogs".to_string()])];
    let (rencord, voice) = (Rencord::load(None), VoicePrefs::default());
    let got = changes(&found, &now(&rencord, &prefs, &voice, &last, &searches));
    assert_eq!(edit(&got, "Channel list width").edit, Edit::Pref("sidebar_width", json!(359.0)));
    assert_eq!(edit(&got, "GIF picker width").edit, Edit::Pref("picker_size", json!([PICKER_AS_CHAT, crate::ui::PICKER_HEIGHT])));
    assert_eq!(edit(&got, "Appearance").edit, Edit::ThemeBase("onyx".into()));
    assert_eq!(edit(&got, "Sounds").edit, Edit::Pref("muted_cues", json!(["mute", "user_join"])));
    let Edit::LastChannels(places) = &edit(&got, "Last open channels").edit else { panic!() };
    assert_eq!(*places, HashMap::from([(Some(Id(10)), Id(11)), (Some(Id(20)), Id(99)), (None, Id(1))]), "where RustCord last was stays");
    assert_eq!(edit(&got, "Searches").edit, Edit::Searches(vec![(Id(10), vec!["dogs".into(), "cats".into()])]));
    for c in &got {
        if let Edit::Pref(key, value) = &c.edit {
            with_field(&prefs, key, value).unwrap();
        }
    }
}

#[test]
fn nothing_there_changes_nothing() {
    for found in [Found::default(), stores(json!({ "MediaEngineStore": null, "AccessibilityStore": [], "SearchStore": { "history": 5 }, "notifications": "?" }))] {
        assert!(fresh(&found).is_empty());
    }
    // And a value a field can't hold is refused whole.
    let prefs = LocalPrefs::default();
    assert!(with_field(&prefs, "sidebar_width", &json!("wide")).is_err());
    assert!(with_field(&prefs, "no_such_field", &json!(1)).is_err());
    // An import while you stream must not switch Streamer Mode off.
    let live = crate::features::LocalPrefs { streamer_mode_for_stream: true, hour24: true, ..Default::default() };
    let (mut after, _) = with_field(&live, "send_button", &json!(true)).unwrap();
    after.keep_unsaved(&live);
    assert!(after.streamer_mode_for_stream && after.hour24);
    let (changed, before) = with_field(&prefs, "send_button", &json!(!prefs.send_button)).unwrap();
    let (back, _) = with_field(&changed, "send_button", &before).unwrap();
    assert_eq!(serde_json::to_value(back).unwrap(), serde_json::to_value(prefs).unwrap());
}

#[test]
fn quickcss_is_added_under_yours() {
    assert_eq!(merge_css("", "a{}\n").as_deref(), Some("a{}\n"));
    assert_eq!(merge_css("b{}\n", "a{}\n").as_deref(), Some("b{}\n\na{}\n"));
    assert_eq!(merge_css("b{}\na{}", " a{} "), None, "in there already");
    assert_eq!(merge_css("b{}", " \n"), None);
}

#[test]
fn the_apps_on_this_computer() {
    let dir = tempfile::tempdir().unwrap();
    let make = |p: &str| {
        let p = dir.path().join(p);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, r#"{"plugins":{"MemberCount":{"enabled":true}},"enabledThemes":["a.css","../secret.css","gone.css"]}"#).unwrap();
    };
    let found = || sources_in(&dir.path().join("c"), Some(&dir.path().join("f")));
    assert!(found().is_empty());
    make("c/discord/Local Storage/leveldb/LOCK");
    assert_eq!(found().iter().map(|s| (s.name, s.mods.is_some())).collect::<Vec<_>>(), [("Discord", false)]);
    make("c/Vencord/settings/settings.json");
    make("f/dev.vencord.Vesktop/config/vesktop/settings/settings.json");
    let now = found();
    assert_eq!(now.iter().map(|s| (s.name, s.storage.is_some(), s.app.is_some())).collect::<Vec<_>>(), [("Vesktop", false, true), ("Vencord", true, false)], "Discord's own storage comes with Vencord");
    make("f/dev.vencord.Vesktop/config/vesktop/themes/a.css");
    make("f/dev.vencord.Vesktop/config/vesktop/secret.css");
    let loaded = load(&now[0]);
    assert_eq!(loaded.themes.len(), 1, "only files right in the themes folder that are there: {:?}", loaded.themes);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    // (Vencord's storage folder here has nothing in it.)
    assert_eq!(load(&now[1]).problems.len(), 1);
}

/// This computer's own Vesktop against its own RustCord (`--ignored`): what an
/// import would list. Only names and values of settings, no message or name.
#[test]
#[ignore]
fn on_this_computer() {
    // (Tests have no RustCord folder of their own; this one only reads.)
    let config = directories::BaseDirs::new().unwrap().config_dir().join("rustcord");
    let rencord = Rencord::load(Some(config.join("rencord.json")));
    let prefs = crate::features::load_prefs(Some(&config));
    let voice: VoicePrefs = serde_json::from_str(&std::fs::read_to_string(config.join("voice.json")).unwrap()).unwrap();
    let source = &sources()[0];
    let found = load(source);
    println!("{} (problems: {:?})\nnot here: {:?}", source.name, found.problems, found.missing());
    for c in changes(&found, &now(&rencord, &prefs, &voice, &HashMap::new(), &[])) {
        println!("{:?} | {} {} | {} -> {}", c.group, c.what, c.detail, c.now, c.then);
    }
}
