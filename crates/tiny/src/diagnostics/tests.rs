use super::Sink;
use std::fs;

#[test]
fn policy_is_local_and_reservation_is_lazy_and_exclusive() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let logs = path.join("logs");
    let settings = path.join("config.toml");
    fs::write(
        &settings,
        "[logging]\nlevel='off'\n[logging.overrides]\ntiny='trace'",
    )
    .unwrap();
    let sink = Sink::new(path, path, "tiny");
    let silent = Sink::new(path, path, "other");
    silent.record("error", format_args!("must be filtered"));
    assert!(!logs.exists());
    sink.record("trace", format_args!("bounded\nrecord"));
    let file = fs::read_dir(&logs)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "log"))
        .unwrap();
    assert!(
        file.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("tiny-")
    );
    let marker = fs::File::open(file.with_extension("log.lock")).unwrap();
    assert!(marker.try_lock().is_err());
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains(" TRACE tiny pid="));
    assert!(text.ends_with("bounded\\nrecord\n"));
    assert_eq!(text.lines().count(), 1);
    sink.record("trace", format_args!("{}", "Ü".repeat(34_000)));
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.ends_with(" [truncated]\n") && text.lines().last().unwrap().len() < 66_000);
    drop(sink);
    marker.try_lock().unwrap();
}

#[test]
fn invalid_override_falls_back_and_blocked_directory_is_optional() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    fs::write(
        path.join("config.toml"),
        "[logging]\nlevel='warn'\n[logging.overrides]\nactor='invalid'",
    )
    .unwrap();
    let sink = Sink::new(path, path, "actor");
    sink.record("info", format_args!("filtered"));
    let logs = path.join("logs");
    assert!(!logs.exists());
    fs::write(&logs, "obstruction").unwrap();
    sink.record("warn", format_args!("unavailable"));
    assert_eq!(fs::read_to_string(logs).unwrap(), "obstruction");
}

#[test]
fn missing_configuration_uses_info_and_malformed_toml_uses_defaults() {
    for document in [None, Some("[logging]\nlevel='off'\ncanary = [")] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        if let Some(text) = document {
            fs::write(path.join("config.toml"), text).unwrap();
        }
        let sink = Sink::new(path, path, "fixture");
        sink.record("debug", format_args!("filtered"));
        assert!(!path.join("logs").exists());
        sink.record("info", format_args!("visible"));
        assert!(path.join("logs").exists());
    }
}

#[test]
fn cold_start_writers_have_independent_lifetimes() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("logs");
    let first = Sink::new(root.path(), root.path(), "tiny");
    let second = Sink::new(root.path(), root.path(), "tiny");
    first.record("info", format_args!("started first"));
    second.record("info", format_args!("started second"));
    let logs = fs::read_dir(directory)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "log"))
        .collect::<Vec<_>>();
    assert_eq!(logs.len(), 2);
    for (index, path) in logs.iter().enumerate() {
        let text = fs::read_to_string(path).unwrap();
        assert_ne!(
            text.contains("started first"),
            text.contains("started second")
        );
        assert!(
            fs::File::open(path.with_extension("log.lock"))
                .unwrap()
                .try_lock()
                .is_err(),
            "writer {index}"
        );
    }
}

#[test]
fn fresh_policy_after_restart_does_not_replace_operator_configuration() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let settings = path.join("config.toml");
    for (value, enabled) in [("off", false), ("debug", true)] {
        let document = format!("# operator choices\n[logging]\nlevel='{value}'\n");
        fs::write(&settings, &document).unwrap();
        Sink::new(path, path, "fixture").record("debug", format_args!("startup"));
        assert_eq!(path.join("logs").exists(), enabled);
        assert_eq!(fs::read_to_string(&settings).unwrap(), document);
    }
}
