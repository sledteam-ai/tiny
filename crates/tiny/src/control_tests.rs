use super::*;
use crate::history_tests::{CAPABILITIES, Fixture, SERV, run_with_timeout, wait_for};
use serde_json::{Value, json};

const A: &str = "#01J00000000000000000000001";
const B: &str = "#01J00000000000000000000002";
const C: &str = "#01J00000000000000000000003";

pub(crate) struct SocketFixture {
    root: PathBuf,
    id: Identity,
}

impl SocketFixture {
    pub(crate) fn new() -> Self {
        let root = std::env::temp_dir().join(format!("tc-{}", ulid::Ulid::new()));
        fs::create_dir(&root).unwrap();
        Self {
            root,
            id: Identity {
                trip_id: ulid::Ulid::new().to_string(),
                console_id: ulid::Ulid::new().to_string(),
                surface_id: ulid::Ulid::new().to_string(),
            },
        }
    }

    fn path(&self) -> PathBuf {
        self.root.join("tiny").join(&self.id.surface_id)
    }

    pub(crate) fn start(&self, fixture: &Fixture) -> tokio::task::JoinHandle<io::Result<()>> {
        let endpoint = Endpoint::bind(&self.root, self.id.clone()).unwrap();
        tokio::task::spawn_local(endpoint.serve(fixture.ui.clone(), fixture.client.clone()))
    }

    pub(crate) fn call(&self, operation: Value) -> tokio::task::JoinHandle<Value> {
        self.call_as(operation, self.id.clone())
    }

    fn call_as(&self, operation: Value, id: Identity) -> tokio::task::JoinHandle<Value> {
        let path = self.path();
        tokio::task::spawn_local(async move {
            let mut stream = UnixStream::connect(path).await.unwrap();
            let request = json!({"schema_version": 1, "identity": id, "operation": operation});
            stream
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            let mut response = String::new();
            BufReader::new(stream)
                .read_line(&mut response)
                .await
                .unwrap();
            serde_json::from_str(&response).unwrap()
        })
    }
}

impl Drop for SocketFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn inspect() -> Value {
    json!({"kind":"inspect"})
}
fn join(channel: &str) -> Value {
    json!({"kind":"join", "channel":channel, "label":"Live channel"})
}
fn part(channel: &str) -> Value {
    json!({"kind":"part", "channel":channel})
}

#[test]
fn socket_identity_permissions_and_stale_files_are_generation_safe() {
    let fixture = SocketFixture::new();
    let endpoint = Endpoint::bind(&fixture.root, fixture.id.clone()).unwrap();
    assert_eq!(fs::metadata(fixture.path()).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(fixture.root.join("tiny")).unwrap().mode() & 0o777,
        0o700
    );
    assert!(Endpoint::bind(&fixture.root, fixture.id.clone()).is_err());
    drop(endpoint);
    assert!(!fixture.path().exists());
    // Simulate the inode surviving an abrupt process death.
    drop(StdListener::bind(fixture.path()).unwrap());
    assert!(Endpoint::bind(&fixture.root, fixture.id.clone()).is_err());
    assert!(fixture.path().exists());
    let long = fixture.root.join("a".repeat(100));
    fs::create_dir(&long).unwrap();
    assert!(Endpoint::bind(&long, fixture.id.clone()).is_err());
}

#[test]
fn membership_calls_wait_for_irc_and_preserve_focus_and_late_outcomes() {
    run_with_timeout(Duration::from_secs(18), async {
        let mut fixture = Fixture::connect(CAPABILITIES).await;
        let socket = SocketFixture::new();
        let endpoint = socket.start(&fixture);
        let unavailable = socket.call(inspect()).await.unwrap();
        assert_eq!(unavailable["membership"]["connection"], "unavailable");
        let mut incorrect = socket.id.clone();
        incorrect.console_id = ulid::Ulid::new().to_string();
        assert_eq!(
            socket.call_as(join(A), incorrect).await.unwrap()["status"],
            "invalid"
        );

        fixture
            .send(&[format!(":test 376 {} :End of MOTD", fixture.nick())])
            .await;
        wait_for(|| fixture.ui.joins.ready(&fixture.client)).await;
        fixture.join(A).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A))).await;
        let focus = fixture.ui.current_tab();

        let joining = socket.call(join(B));
        assert_eq!(
            fixture.until(|line| line.starts_with("JOIN ")).await,
            format!("JOIN {B}")
        );
        let snapshot = socket.call(inspect()).await.unwrap();
        assert_eq!(snapshot["membership"]["confirmed_terrain"], json!([A]));
        assert_eq!(snapshot["membership"]["pending_joins"], json!([B]));
        assert!(!joining.is_finished());
        assert_eq!(socket.call(part(B)).await.unwrap()["status"], "busy");
        fixture.send(&["PING :during-control"]).await;
        assert_eq!(
            fixture.until(|line| line.starts_with("PONG ")).await,
            "PONG during-control"
        );
        fixture
            .send(&[format!(":peer!u@h PRIVMSG {A} :live-during-control")])
            .await;
        wait_for(|| fixture.screen().contains("live-during-control")).await;
        for key in "typed-during-control".chars().chain(['\r']) {
            fixture.scroll(term_input::Key::Char(key)).await;
        }
        assert_eq!(
            fixture
                .until(|line| line.starts_with(&format!("PRIVMSG {A}")))
                .await,
            format!("PRIVMSG {A} :typed-during-control")
        );
        assert!(!joining.is_finished());
        fixture.join(B).await;
        assert_eq!(joining.await.unwrap()["status"], "joined");
        assert_eq!(fixture.ui.current_tab(), focus);
        assert_eq!(
            socket.call(join(B)).await.unwrap()["status"],
            "already_joined"
        );

        let refused = socket.call(join(C));
        fixture.until(|line| line == format!("JOIN {C}")).await;
        fixture
            .send(&[format!(
                ":test 471 {} {C} :Terrain channel already has a musher connection",
                fixture.nick()
            )])
            .await;
        let refused = refused.await.unwrap();
        assert_eq!(refused["status"], "refused");
        assert_eq!(refused["numeric"], 471);
        assert_eq!(
            refused["reason"],
            "Terrain channel already has a musher connection"
        );

        let absence = || json!({"kind":"inspect_absence","channel": B});
        assert_eq!(socket.call(absence()).await.unwrap()["status"], "busy");
        let parting = socket.call(part(B));
        fixture
            .until(|line| line.starts_with(&format!("PART {B}")))
            .await;
        let snapshot = socket.call(inspect()).await.unwrap();
        assert_eq!(snapshot["membership"]["confirmed_terrain"], json!([A, B]));
        assert_eq!(snapshot["membership"]["pending_parts"], json!([B]));
        assert!(!parting.is_finished());
        assert_eq!(socket.call(join(B)).await.unwrap()["status"], "busy");
        assert_eq!(parting.await.unwrap()["status"], "unconfirmed");
        // A PART arriving after the response still removes membership and the tab.
        fixture
            .send(&[format!(":{}!u@h PART {B}", fixture.nick())])
            .await;
        wait_for(|| !fixture.ui.joins.is_joined(SERV, ChanNameRef::new(B))).await;
        let verified = socket.call(absence()).await.unwrap();
        assert_eq!(verified["status"], "ok");
        assert_eq!(verified["membership"]["confirmed_channels"], json!([A]));
        assert_eq!(
            socket.call(part(B)).await.unwrap()["status"],
            "already_absent"
        );
        assert_eq!(fixture.ui.current_tab(), focus);

        let joining = socket.call(join(C));
        fixture.until(|line| line == format!("JOIN {C}")).await;
        assert_eq!(joining.await.unwrap()["status"], "unconfirmed");
        assert_eq!(
            socket.call(inspect()).await.unwrap()["membership"]["pending_joins"],
            json!([C])
        );
        fixture.join(C).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(C))).await;
        assert_eq!(fixture.ui.current_tab(), focus);
        assert_eq!(
            socket.call(inspect()).await.unwrap()["membership"]["confirmed_terrain"],
            json!([A, C])
        );
        // Closing an earlier tab must keep the unrelated selected tab and composer.
        fixture.ui.focus_chan_tab(SERV, ChanNameRef::new(C));
        let focused = fixture.ui.current_tab();
        let parting = socket.call(part(A));
        fixture
            .until(|line| line.starts_with(&format!("PART {A}")))
            .await;
        fixture
            .send(&[format!(
                ":test 442 {} {A} :You're not on that channel",
                fixture.nick()
            )])
            .await;
        assert_eq!(parting.await.unwrap()["status"], "parted");
        assert_eq!(fixture.ui.current_tab(), focused);
        assert_eq!(
            socket.call(inspect()).await.unwrap()["membership"]["confirmed_terrain"],
            json!([C])
        );
        endpoint.abort();
        let _ = endpoint.await;
        assert!(!socket.path().exists());
    });
}

#[test]
fn reconnect_invalidates_pending_and_reports_automatic_joins_until_confirmed() {
    run_with_timeout(Duration::from_secs(12), async {
        let mut fixture = Fixture::connect(CAPABILITIES).await;
        let socket = SocketFixture::new();
        let endpoint = socket.start(&fixture);
        fixture
            .send(&[format!(":test 376 {} :End of MOTD", fixture.nick())])
            .await;
        wait_for(|| fixture.ui.joins.ready(&fixture.client)).await;
        fixture.join(A).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A))).await;
        let joining = socket.call(join(B));
        fixture.until(|line| line == format!("JOIN {B}")).await;
        let parting = socket.call(part(A));
        fixture
            .until(|line| line.starts_with(&format!("PART {A}")))
            .await;
        let old_nick = fixture.nick();
        fixture.reconnect(CAPABILITIES).await;
        assert_eq!(joining.await.unwrap()["status"], "unconfirmed");
        assert_eq!(parting.await.unwrap()["status"], "unconfirmed");
        assert_ne!(fixture.nick(), old_nick);
        assert_eq!(
            socket.call(inspect()).await.unwrap()["membership"]["connection"],
            "unavailable"
        );
        fixture
            .send(&[format!(":test 376 {} :End of MOTD", fixture.nick())])
            .await;
        fixture.until(|line| line == format!("JOIN {A}")).await;
        let snapshot = socket.call(inspect()).await.unwrap();
        assert_eq!(snapshot["membership"]["pending_joins"], json!([A]));
        assert_eq!(snapshot["membership"]["confirmed_channels"], json!([]));
        assert_eq!(socket.call(part(A)).await.unwrap()["status"], "busy");
        fixture.join(A).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A))).await;
        let snapshot = socket.call(inspect()).await.unwrap();
        assert_eq!(snapshot["identity"]["surface_id"], socket.id.surface_id);
        assert_eq!(snapshot["membership"]["confirmed_channels"], json!([A]));
        endpoint.abort();
        let _ = endpoint.await;
    });
}

#[test]
fn ordinary_quit_cancels_presentation_deadlines() {
    run_with_timeout(Duration::from_secs(3), async {
        let fixture = Fixture::connect(CAPABILITIES).await;
        let expiry = fixture
            .ui
            .deadline(tokio::time::Instant::now() + Duration::from_secs(30));
        fixture.ui.quit(None);
        assert!(!expiry.await);
    });
}
