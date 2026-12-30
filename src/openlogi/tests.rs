use super::*;

pub(crate) const FIXTURE: &str = include_str!("../../tests/fixtures/openlogi.toml");
const DEV: &str = "serial:0000testmx01";

fn semantic(s: &str) -> toml::Value {
    toml::from_str::<toml::Table>(s)
        .map(toml::Value::Table)
        .unwrap()
}

fn record(target: Target, change: &Change) -> Link {
    Link {
        arquivo: "x".into(),
        dispositivo: DEV.into(),
        tipo: target.kind().into(),
        alvo: target.id().into(),
        atalho: "F20".into(),
        anterior: change.previous.clone(),
        criou_anel: change.created_ring,
    }
}

/// Vincula, confere o resultado, desfaz e exige o conteúdo original.
fn roundtrip(source: &str, target: Target) -> (String, Change) {
    let mut doc = parse(source).unwrap();
    let change = link(&mut doc, DEV, target, "F20").unwrap().unwrap();
    let edited = doc.to_string();
    let mut again = parse(&edited).unwrap();
    assert!(
        link(&mut again, DEV, target, "F20").unwrap().is_none(),
        "idempotente"
    );
    assert!(unlink(&mut again, &record(target, &change)).unwrap());
    assert_eq!(
        semantic(&again.to_string()),
        semantic(source),
        "{target:?}\n{edited}\n--\n{again}"
    );
    (edited, change)
}

#[test]
fn every_button_and_slot_roundtrips() {
    for (id, _) in BUTTONS {
        roundtrip(FIXTURE, Target::Button(id));
    }
    for (id, _, _) in SLOTS {
        let (edited, _) = roundtrip(FIXTURE, Target::Slot(id));
        let v = semantic(&edited);
        let slot = &v["devices"][DEV]["action_ring"]["default"]["slots"][id];
        assert_eq!(slot["action"]["CustomShortcut"].as_str(), Some("F20"));
        assert_eq!(slot["label"].as_str(), Some("Ditado"));
        assert_eq!(slot["icon"].as_str(), Some("Keyboard"));
    }
}

#[test]
fn button_edit_preserves_everything_else() {
    let (edited, change) = roundtrip(FIXTURE, Target::Button("Forward"));
    assert_eq!(change.replaced, "MouseForward");
    let expected = FIXTURE.replace(
        "Forward= \"MouseForward\" # avançar",
        "Forward= { HoldShortcut = \"F20\" } # avançar",
    );
    assert_eq!(edited, expected);
}

#[test]
fn occupied_and_empty_slots_are_named() {
    let mut doc = parse(FIXTURE).unwrap();
    let c = link(&mut doc, DEV, Target::Slot("BottomRight"), "F20")
        .unwrap()
        .unwrap();
    assert_eq!(c.replaced, "atalho Ctrl+Space");
    let c = link(&mut doc, DEV, Target::Slot("Left"), "F20")
        .unwrap()
        .unwrap();
    assert_eq!(c.replaced, "nada (espaço vazio)");
    assert!(c.previous.is_none() && !c.created_ring);
    assert!(
        doc.to_string()
            .contains("# comentário que precisa sobreviver")
    );
}

#[test]
fn warns_when_the_button_opens_the_ring() {
    let mut doc = parse(FIXTURE).unwrap();
    let c = link(&mut doc, DEV, Target::Button("Back"), "F20")
        .unwrap()
        .unwrap();
    assert!(c.replaced.contains("abre o Anel"));
}

#[test]
fn gesture_map_binding_is_replaced_and_restored() {
    let source = format!(
        "{FIXTURE}\n[devices.\"{DEV}\".bindings.GestureButton]\nUp = \"MissionControl\"\nClick = \"AppExpose\"\n"
    );
    let (edited, change) = roundtrip(&source, Target::Button("GestureButton"));
    assert_eq!(change.replaced, "os gestos deste botão");
    let v = semantic(&edited);
    assert_eq!(
        v["devices"][DEV]["bindings"]["GestureButton"]
            .as_table()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn ring_never_written_gets_all_factory_slots_and_is_removed_again() {
    let source = "schema_version = 11\n\n[devices.\"serial:0000testmx01\".identity]\ndisplay_name = \"MX\"\ncodename = \"MX\"\nkind = \"mouse\"\n";
    let (edited, change) = roundtrip(source, Target::Slot("Left"));
    assert!(change.created_ring);
    let slots = semantic(&edited);
    let slots = slots["devices"][DEV]["action_ring"]["default"]["slots"]
        .as_table()
        .unwrap()
        .clone();
    assert_eq!(slots.len(), 8);
    assert_eq!(slots["Top"]["action"].as_str(), Some("Cut"));

    // dois espaços sobre um anel criado por nós, desfeitos do mais novo ao mais antigo
    let mut doc = parse(source).unwrap();
    let a = link(&mut doc, DEV, Target::Slot("Top"), "F20")
        .unwrap()
        .unwrap();
    let b = link(&mut doc, DEV, Target::Slot("Right"), "F20")
        .unwrap()
        .unwrap();
    assert!(unlink(&mut doc, &record(Target::Slot("Right"), &b)).unwrap());
    assert!(unlink(&mut doc, &record(Target::Slot("Top"), &a)).unwrap());
    assert_eq!(semantic(&doc.to_string()), semantic(source));
}

#[test]
fn unlink_leaves_a_value_the_user_changed() {
    let mut doc = parse(FIXTURE).unwrap();
    let c = link(&mut doc, DEV, Target::Button("Forward"), "F20")
        .unwrap()
        .unwrap();
    let changed = doc
        .to_string()
        .replace("{ HoldShortcut = \"F20\" }", "\"Copy\"");
    let mut doc = parse(&changed).unwrap();
    assert!(!unlink(&mut doc, &record(Target::Button("Forward"), &c)).unwrap());
    assert_eq!(doc.to_string(), changed);
}

#[test]
fn refusals() {
    assert!(parse(&FIXTURE.replace("schema_version = 11", "schema_version = 12")).is_err());
    assert!(parse("a = 1").is_err());
    assert!(parse("= quebrado").is_err());
    let mut doc = parse(FIXTURE).unwrap();
    assert!(link(&mut doc, "serial:naoexiste", Target::Button("Back"), "F20").is_err());
    assert_eq!(doc.to_string(), FIXTURE);
    assert!(Target::button("LeftClick").is_none());
    assert_eq!(
        Target::slot("base-direita"),
        Some(Target::Slot("BottomRight"))
    );
}

#[test]
fn per_app_ring_without_shortcut_is_reported() {
    let source = format!(
        "{FIXTURE}\n[devices.\"{DEV}\".action_ring.per_app.\"exe:code.exe\".slots.Top]\naction = \"Copy\"\n\n[devices.\"{DEV}\".action_ring.per_app.\"exe:word.exe\".slots.Top]\naction = {{ CustomShortcut = \"F20\" }}\n"
    );
    let doc = parse(&source).unwrap();
    assert_eq!(apps_without_shortcut(&doc, DEV, "F20"), ["exe:code.exe"]);
    let d = &devices(&doc, "F20")[0];
    assert!(d.warnings.iter().any(|w| w.contains("exe:code.exe")));
    assert_eq!(d.name, "MX Master 3S");
    assert_eq!(d.buttons.len(), 5);
    assert_eq!(d.slots[2].current, "vazio");
}

#[test]
fn write_is_guarded() {
    let dir = std::env::temp_dir().join(format!("ditado-ol-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, "schema_version = 11\n").unwrap();
    // alterado desde a leitura
    assert!(write(&path, "outra coisa", "novo").is_err());
    // bloqueado por outro escritor, do mesmo jeito que o OpenLogi bloqueia
    let lock = std::fs::File::create(dir.join("config.toml.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(write(&path, "schema_version = 11\n", "novo").is_err());
    drop(lock);
    let backup = write(&path, "schema_version = 11\n", "novo").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "novo");
    assert_eq!(
        std::fs::read_to_string(backup).unwrap(),
        "schema_version = 11\n"
    );
}
