//! One request per local connection. All membership work runs on Tiny's existing
//! LocalSet, so waiting for an IRC reply never holds a UI or IRC-state borrow.
use crate::{
    joins::{self, AccessOutcome, MembershipSnapshot, PartOutcome},
    sledteam_session::is_canonical_ulid,
    ui::UI,
};
use libtiny_client::Client;
use libtiny_common::ChanNameRef;
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    fs::{self, DirBuilder},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    os::unix::net::UnixListener as StdListener,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::oneshot,
    task::JoinSet,
    time::timeout,
};

const IO_TIMEOUT: Duration = Duration::from_secs(2);
const MEMBERSHIP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_FRAME: usize = 64 * 1024;
const MAX_CALLS: usize = 16;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Identity {
    trip_id: String,
    console_id: String,
    surface_id: String,
}

impl Identity {
    fn from_env() -> io::Result<Self> {
        fn id(name: &str) -> io::Result<String> {
            let value = std::env::var(name).unwrap_or_default();
            if !is_canonical_ulid(&value) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid {name}"),
                ));
            }
            Ok(value)
        }
        Ok(Self {
            trip_id: id("SLEDTEAM_TRIP_ID")?,
            console_id: id("SLEDTEAM_CONSOLE_INSTANCE_ID")?,
            surface_id: id("SLEDTEAM_SURFACE_INSTANCE_ID")?,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema_version: u32,
    identity: Identity,
    operation: Operation,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Inspect,
    InspectAbsence { channel: String },
    Join { channel: String, label: String },
    Part { channel: String },
    Exit,
}

#[derive(Serialize)]
struct Response<'a> {
    schema_version: u32,
    identity: &'a Identity,
    pid: u32,
    #[serde(flatten)]
    result: Outcome,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Ok {
        membership: MembershipSnapshot,
    },
    Joined,
    AlreadyJoined,
    Parted,
    AlreadyAbsent,
    Accepted,
    Refused {
        reason: String,
        numeric: Option<u16>,
    },
    Unavailable {
        reason: &'static str,
    },
    Unconfirmed {
        reason: &'static str,
    },
    Busy,
    Invalid {
        reason: &'static str,
    },
}

pub(crate) struct Endpoint {
    listener: StdListener,
    identity: Identity,
    socket: SocketFile,
}

struct SocketFile {
    path: PathBuf,
    inode: (u64, u64),
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|m| (m.dev(), m.ino()) == self.inode) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Endpoint {
    pub(crate) fn from_env(managed: bool) -> io::Result<Option<Self>> {
        let Some(root) = std::env::var_os("SLEDTEAM_TINY_CONTROL_ROOT").filter(|_| managed) else {
            return Ok(None);
        };
        let identity = Identity::from_env()?;
        Self::bind(Path::new(&root), identity).map(Some)
    }

    pub(crate) fn presentation(&self) -> crate::presentation_cue::Context {
        crate::presentation_cue::Context::from_env(self.identity.clone())
    }

    fn bind(root: &Path, identity: Identity) -> io::Result<Self> {
        if !root.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Tiny socket root must be absolute",
            ));
        }
        let directory = root.join("tiny");
        // The installed socket root already exists. Directory traversal protects
        // the stream even on Unix systems that ignore its inode permissions.
        match DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
        let metadata = fs::symlink_metadata(&directory)?;
        if !metadata.is_dir()
            || metadata.mode() & 0o777 != 0o700
            || metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "expected owner-only Tiny socket directory",
            ));
        }
        let path = directory.join(&identity.surface_id);
        // The compact filename fits typical installed paths on Unix. A Surface
        // identity is admitted once, so even a stale occupied name must never
        // be replaced by a different process generation.
        let listener = StdListener::bind(&path).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("bind Tiny control socket {}: {error}", path.display()),
            )
        })?;
        let metadata = fs::symlink_metadata(&path)?;
        let socket = SocketFile {
            path,
            inode: (metadata.dev(), metadata.ino()),
        };
        fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            identity,
            socket,
        })
    }

    pub(crate) async fn serve(self, ui: UI, client: Client) -> io::Result<()> {
        let Endpoint {
            listener,
            identity,
            socket: _socket,
        } = self;
        let listener = UnixListener::from_std(listener)?;
        crate::diagnostics::record(
            "debug",
            format_args!(
                "managed control listening surface_id={}",
                identity.surface_id
            ),
        );
        let mut calls = JoinSet::new();
        let exiting = Rc::new(Cell::new(false));
        loop {
            tokio::select! {
                Some(_) = calls.join_next(), if !calls.is_empty() => {}
                accepted = listener.accept(), if calls.len() < MAX_CALLS => {
                    let (stream, _) = accepted?;
                    calls.spawn_local(serve_call(stream, identity.clone(), ui.clone(), client.clone(), exiting.clone()));
                }
            }
        }
    }
}

async fn read_request(stream: &mut UnixStream) -> io::Result<Request> {
    let mut frame = Vec::new();
    let mut reader = BufReader::new(stream).take((MAX_FRAME + 1) as u64);
    reader.read_until(b'\n', &mut frame).await?;
    if frame.len() > MAX_FRAME || frame.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid request frame",
        ));
    }
    Ok(serde_json::from_slice(&frame)?)
}

async fn serve_call(
    mut stream: UnixStream,
    identity: Identity,
    ui: UI,
    mut client: Client,
    exiting: Rc<Cell<bool>>,
) {
    let mut exit = false;
    let result = match timeout(IO_TIMEOUT, read_request(&mut stream)).await {
        Ok(Ok(request)) if request.schema_version == 1 && request.identity == identity => {
            if exiting.get() {
                Outcome::Unavailable {
                    reason: "Tiny is shutting down.",
                }
            } else if matches!(request.operation, Operation::Exit) {
                exiting.set(true);
                exit = true;
                Outcome::Accepted
            } else {
                operate(&ui, &mut client, request.operation).await
            }
        }
        Ok(Ok(_)) => Outcome::Invalid {
            reason: "Incorrect instance identity or schema version.",
        },
        _ => Outcome::Invalid {
            reason: "Malformed, oversized or incomplete request.",
        },
    };
    // Helmsman owns reminders for failed retirement checks across calls.
    let (level, outcome) = match &result {
        Outcome::Ok { .. } => ("trace", "observed"),
        Outcome::Joined => ("debug", "joined"),
        Outcome::AlreadyJoined => ("debug", "already_joined"),
        Outcome::Parted => ("debug", "parted"),
        Outcome::AlreadyAbsent => ("debug", "already_absent"),
        Outcome::Accepted => ("debug", "exit_accepted"),
        Outcome::Refused { .. } => ("debug", "refused"),
        Outcome::Unavailable { .. } => ("debug", "unavailable"),
        Outcome::Unconfirmed { .. } => ("debug", "unconfirmed"),
        Outcome::Busy => ("debug", "busy"),
        Outcome::Invalid { .. } => ("debug", "invalid"),
    };
    crate::diagnostics::record(
        level,
        format_args!(
            "managed control result={outcome} surface_id={}",
            identity.surface_id
        ),
    );
    let response = Response {
        schema_version: 1,
        identity: &identity,
        pid: std::process::id(),
        result,
    };
    if let Ok(mut frame) = serde_json::to_vec(&response) {
        frame.push(b'\n');
        if frame.len() <= MAX_FRAME {
            if !matches!(
                timeout(IO_TIMEOUT, stream.write_all(&frame)).await,
                Ok(Ok(()))
            ) {
                crate::diagnostics::record(
                    "debug",
                    format_args!("managed control reply delivery unconfirmed"),
                );
            }
        }
    }
    if exit {
        ui.quit(None);
    }
}

fn terrain_id(channel: &str) -> Option<&str> {
    channel.strip_prefix('#').filter(|id| is_canonical_ulid(id))
}

async fn operate(ui: &UI, client: &mut Client, operation: Operation) -> Outcome {
    let serv = client.get_serv_name().to_owned();
    match operation {
        Operation::Inspect | Operation::InspectAbsence { .. } => {
            // Read the tab and JOIN intent in one UI turn. A delayed Vocal
            // departure must not race a second client-initiated PART.
            if let Operation::InspectAbsence { channel } = operation {
                if terrain_id(&channel).is_none() {
                    return Outcome::Invalid {
                        reason: "Expected a canonical Terrain Channel.",
                    };
                }
                if ui.chan_tab_exists(&serv, ChanNameRef::new(&channel)) {
                    return Outcome::Busy;
                }
            }
            Outcome::Ok {
                membership: ui.joins.snapshot(ui, client),
            }
        }
        Operation::Join { channel, label } => {
            let Some(id) = terrain_id(&channel)
                .filter(|_| !label.trim().is_empty() && !label.chars().any(char::is_control))
            else {
                return Outcome::Invalid {
                    reason: "JOIN requires a canonical Terrain Channel and a nonblank label.",
                };
            };
            if !ui.joins.ready(client) {
                return Outcome::Unavailable {
                    reason: "Vocal is unavailable.",
                };
            }
            if ui.joins.pending(&serv, ChanNameRef::new(&channel)) {
                return Outcome::Busy;
            }
            ui.set_sledteam_channel_label(&serv, id, label);
            let (send, receive) = oneshot::channel();
            joins::access_canonical(ui, Some(client), &serv, id, move |outcome| {
                let _ = send.send(outcome);
                false
            });
            let result = match timeout(MEMBERSHIP_TIMEOUT, receive).await {
                Ok(Ok(AccessOutcome::Joined)) => Outcome::Joined,
                Ok(Ok(AccessOutcome::AlreadyJoined)) => Outcome::AlreadyJoined,
                Ok(Ok(AccessOutcome::Refused { reason, numeric })) => {
                    Outcome::Refused { reason, numeric }
                }
                Ok(Ok(AccessOutcome::Unsent(reason))) => Outcome::Unavailable { reason },
                Ok(Ok(AccessOutcome::Unconfirmed(reason))) => Outcome::Unconfirmed { reason },
                _ => Outcome::Unconfirmed {
                    reason: "JOIN confirmation timed out.",
                },
            };
            ui.draw();
            result
        }
        Operation::Part { channel } => {
            if terrain_id(&channel).is_none() {
                return Outcome::Invalid {
                    reason: "PART requires a canonical Terrain Channel.",
                };
            }
            let outcome = match joins::part_control(ui, client, ChanNameRef::new(&channel)) {
                Ok(receive) => match timeout(MEMBERSHIP_TIMEOUT, receive).await {
                    Ok(Ok(outcome)) => outcome,
                    _ => PartOutcome::Unconfirmed("PART confirmation timed out."),
                },
                Err(outcome) => outcome,
            };
            ui.draw();
            match outcome {
                PartOutcome::Parted => Outcome::Parted,
                PartOutcome::AlreadyAbsent => Outcome::AlreadyAbsent,
                PartOutcome::Busy => Outcome::Busy,
                PartOutcome::Unsent(reason) => Outcome::Unavailable { reason },
                PartOutcome::Unconfirmed(reason) => Outcome::Unconfirmed { reason },
                PartOutcome::Refused { reason, numeric } => Outcome::Refused {
                    reason,
                    numeric: Some(numeric),
                },
            }
        }
        Operation::Exit => unreachable!(),
    }
}

#[cfg(test)]
#[path = "control_tests.rs"]
pub(crate) mod tests;
