use serde_json::json;
use std::{fs, process::Command};

#[test]
fn managed_launch_failure_uses_installed_policy_without_echoing_session() {
    for level in [
        "off",
        "error",
        "warn",
        "info",
        "debug",
        "trace",
        "obstructed",
    ] {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        let state = root.path().join("isolated");
        fs::create_dir_all(config.join("host")).unwrap();
        fs::create_dir_all(&state).unwrap();
        fs::write(
            config.join("host/install.manifest.json"),
            json!({"schema_version":3,
            "topology":{"config_root":config,"state_root":state}})
            .to_string(),
        )
        .unwrap();
        fs::write(
            config.join("config.toml"),
            format!("[logging]\nlevel='off'\n[logging.overrides]\ntiny='{level}'"),
        )
        .unwrap();
        let logs = state.join("logs");
        if level == "obstructed" {
            fs::write(&logs, "blocked").unwrap();
            fs::write(config.join("config.toml"), "broken [").unwrap();
        }
        let run = |selected: bool| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_tiny"));
            cmd.current_dir(root.path())
                .env("TINY_LOG", "trace")
                .env(
                    "SLEDTEAM_CONFIG_ROOT",
                    if selected {
                        config.clone()
                    } else {
                        root.path().join("absent")
                    },
                )
                .args([
                    "--sledteam-session",
                    "canary-session-private",
                    "--sledteam-vocal",
                    "127.0.0.1:6667",
                ])
                .output()
                .unwrap()
        };
        let reference = run(false);
        let output = run(true);
        assert!(!output.status.success());
        assert_eq!(reference.status, output.status);
        assert_eq!(reference.stdout, output.stdout);
        assert_eq!(reference.stderr, output.stderr);
        assert!(!root.path().join("tiny_debug_logs.txt").exists());
        match level {
            "off" => assert!(!logs.exists()),
            "obstructed" => assert_eq!(fs::read_to_string(logs).unwrap(), "blocked"),
            _ => {
                let path = fs::read_dir(logs)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| p.extension().is_some_and(|ext| ext == "log"))
                    .unwrap();
                let record = fs::read_to_string(path).unwrap();
                assert!(
                    record.contains("ERROR tiny pid=") && record.contains("stage=session"),
                    "{record}"
                );
                assert!(!record.contains("canary"));
            }
        }
    }
}
