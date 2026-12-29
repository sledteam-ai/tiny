use super::*;
use crate::history_tests::{CAPABILITIES, Fixture, run_with_timeout};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn child_payloads_never_enter_installed_diagnostics() {
    // Exercise the real process-global writer and child exchange in isolation.
    const SELECTOR: &str =
        "presentation_cue::diagnostics_tests::child_payloads_never_enter_installed_diagnostics";
    let Some(config) = std::env::var_os("TINY_RESPONSE_TEST_CONFIG").map(PathBuf::from) else {
        for level in ["off", "error", "warn", "info", "debug", "trace"] {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path();
            let config = base.join("config");
            fs::create_dir_all(config.join("host")).unwrap();
            fs::write(
                config.join("host/install.manifest.json"),
                serde_json::json!({
                    "schema_version":3,"topology":{"config_root":config,"state_root":base}
                })
                .to_string(),
            )
            .unwrap();
            fs::write(
                config.join("config.toml"),
                format!("[logging]\nlevel='{level}'"),
            )
            .unwrap();
            let result = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", SELECTOR])
                .env("SLEDTEAM_CONFIG_ROOT", &config)
                .env("TINY_RESPONSE_TEST_CONFIG", &config)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            let logs = base.join("logs");
            if matches!(level, "off" | "error") {
                assert!(!logs.exists());
            } else {
                let file = fs::read_dir(logs)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| p.extension().is_some_and(|ext| ext == "log"))
                    .unwrap();
                let records = fs::read_to_string(file).unwrap();
                assert_eq!(records.matches(" WARN tiny ").count(), 1, "{records}");
                assert!(
                    records.contains("reply malformed") && records.contains("status="),
                    "{records}"
                );
                assert!(!records.contains("PRIVATE") && !records.contains("entity_id"));
                assert_eq!(
                    records.contains("submitting Handlebar"),
                    matches!(level, "debug" | "trace")
                );
            }
        }
        return;
    };
    crate::diagnostics::init();
    let program = config.join("fake-PRIVATE");
    fs::write(
        &program,
        "#!/bin/sh\necho PRIVATE-response\necho PRIVATE-stderr >&2\nexit 23\n",
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let identity = serde_json::from_value(serde_json::json!({
        "trip_id":ulid::Ulid::new().to_string(),"console_id":ulid::Ulid::new().to_string(),
        "surface_id":ulid::Ulid::new().to_string()
    }))
    .unwrap();
    let context = Context {
        identity,
        config_root: config,
        program,
    };
    let receipt = Receipt {
        request_id: ulid::Ulid::new().to_string(),
        command: "PRIVATE",
        entity_id: "PRIVATE-entity".into(),
        parent_id: None,
        outcome: "PRIVATE",
        established_current: None,
        position: None,
    };
    run_with_timeout(Duration::from_secs(5), async {
        let fixture = Fixture::connect(CAPABILITIES).await;
        let error = context.deliver(&fixture.ui, &receipt).await.unwrap_err();
        assert!(error.contains("invalid Handlebar response"), "{error}");
    });
}
