use std::collections::BTreeSet;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use voztra_i18n::{I18n, interpolate};

#[test]
fn embedded_pt_br_and_en_us_have_exact_key_parity() {
    let i18n = I18n::new();
    let pt = i18n.catalog("pt-BR").expect("pt-BR catalog");
    let en = i18n.catalog("en-US").expect("en-US catalog");

    assert_eq!(pt.info.name, "Português (Brasil)");
    assert_eq!(en.info.name, "English (US)");
    assert!(!pt.info.external);
    assert!(!en.info.external);

    let pt_keys: BTreeSet<&str> = pt.strings.keys().map(String::as_str).collect();
    let en_keys: BTreeSet<&str> = en.strings.keys().map(String::as_str).collect();

    let missing_in_en: Vec<&&str> = pt_keys.difference(&en_keys).collect();
    let missing_in_pt: Vec<&&str> = en_keys.difference(&pt_keys).collect();

    assert!(
        missing_in_en.is_empty(),
        "keys missing in en-US.json: {missing_in_en:?}"
    );
    assert!(
        missing_in_pt.is_empty(),
        "keys missing in pt-BR.json: {missing_in_pt:?}"
    );
    assert!(pt_keys.contains("nav.transcription"));
    assert!(pt_keys.contains("model.quant.q8_0"));
    assert!(pt_keys.contains("error.no_model"));
}

#[test]
fn interpolation_and_fallback_chain() {
    let mut i18n = I18n::new();
    assert_eq!(i18n.locale(), "pt-BR");
    assert_eq!(i18n.t("nav.transcription"), "Transcrição");
    assert_eq!(
        i18n.t_args("shell.engine_active", &[("engine", "Whisper")]),
        "Motor ativo: Whisper"
    );

    assert!(i18n.set_locale("en-US"));
    assert_eq!(i18n.t("nav.transcription"), "Transcription");
    assert_eq!(
        i18n.t_args("shell.engine_active", &[("engine", "Gemini")]),
        "Active engine: Gemini"
    );
    assert_eq!(i18n.t("does.not.exist"), "does.not.exist");
    assert!(!i18n.set_locale("xx-YY"));

    // Custom partial locale falls back to en-US, then pt-BR, then raw key.
    i18n.load_json(
        r#"{
            "_meta": { "code": "es-ES", "name": "Español" },
            "nav.transcription": "Transcripción"
        }"#,
        None,
    )
    .expect("load es-ES");
    assert!(i18n.set_locale("es-ES"));
    assert_eq!(i18n.t("nav.transcription"), "Transcripción");
    assert_eq!(i18n.t("nav.history"), "History");
    assert_eq!(i18n.t("unknown.key"), "unknown.key");

    // Unknown placeholder stays intact.
    assert_eq!(
        interpolate("Hello {name}, {missing}!", &[("name", "Voztra")]),
        "Hello Voztra, {missing}!"
    );
}

#[test]
fn runtime_discovery_from_locales_dir() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("voztra-i18n-test-{stamp}"));
    fs::create_dir_all(&dir).unwrap();

    fs::write(
        dir.join("fr-FR.json"),
        r#"{
            "_meta": { "code": "fr-FR", "name": "Français" },
            "nav.transcription": "Transcription",
            "app.tagline": "Transcription locale et cloud"
        }"#,
    )
    .unwrap();
    fs::write(dir.join("broken.json"), "{ not valid json").unwrap();
    fs::write(dir.join("ignore.txt"), "ignored").unwrap();

    let mut i18n = I18n::new();
    let report = i18n.load_dir_report(&dir).expect("read dir");
    assert_eq!(report.loaded.len(), 1);
    assert_eq!(report.loaded[0].code, "fr-FR");
    assert_eq!(report.loaded[0].name, "Français");
    assert!(report.loaded[0].external);
    assert_eq!(report.errors.len(), 1);

    let codes: Vec<String> = i18n
        .available_locales()
        .into_iter()
        .map(|l| l.code)
        .collect();
    assert!(codes.contains(&"pt-BR".to_string()));
    assert!(codes.contains(&"en-US".to_string()));
    assert!(codes.contains(&"fr-FR".to_string()));

    assert!(i18n.set_locale("fr-FR"));
    assert_eq!(i18n.t("app.tagline"), "Transcription locale et cloud");

    let _ = fs::remove_dir_all(&dir);
}
