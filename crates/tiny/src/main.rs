#![allow(clippy::zero_prefixed_literal)]

mod camp_arrival;
mod cli;
mod cmd;
mod command_metadata;
mod config;
mod conn;
mod conn_task;
mod debug_logging;
mod joins;
mod sledserv;
mod sledteam_session;
mod ui;
mod utils;

#[cfg(test)]
mod tests;

use libtiny_client::{Client, SASLAuth, ServerInfo};
use libtiny_common::MsgTarget;
use libtiny_logger::{Logger, LoggerInitError};
use libtiny_tui::TUI;
use ui::UI;

use std::path::PathBuf;
use std::process::exit;

#[macro_use]
extern crate log;

fn main() {
    let cli::Args {
        servers: server_args,
        config_path,
        sledteam_session,
        sledteam_vocal,
    } = cli::parse();
    let sledteam_session = match sledteam_session
        .as_deref()
        .map(sledteam_session::SledteamSession::parse)
        .transpose()
    {
        Ok(session) => session,
        Err(error) => {
            eprintln!("{error}");
            exit(1);
        }
    };
    let config_path = config_path.unwrap_or_else(config::get_config_path);
    if config_path.is_dir() {
        println!("The config path is a directory.");
        ::std::process::exit(1);
    } else if !config_path.is_file() {
        config::generate_default_config(&config_path);
    } else {
        match config::parse_config(&config_path) {
            Err(yaml_err) => {
                println!("Can't parse config file:");
                println!("{yaml_err}");
                exit(1);
            }
            Ok(mut config) => {
                let config_errors = config.validate();
                if !config_errors.is_empty() {
                    println!(
                        "Config file error{}:",
                        if config_errors.len() > 1 { "s" } else { "" }
                    );
                    for error in config_errors {
                        println!("- {error}");
                    }
                    exit(1);
                }

                if let Err(var_error) = config.expand_fields(
                    || dirs::home_dir().and_then(|p| p.into_os_string().into_string().ok()),
                    |s| std::env::var(s).map(Some),
                ) {
                    println!("Config file error:");
                    println!("- Cannot expand variable: {var_error}");
                    exit(1);
                };

                let config = match config.read_passwords() {
                    None => exit(1),
                    Some(config) => config,
                };

                let config::Config {
                    mut servers,
                    defaults,
                    log_dir,
                } = config;

                if let Some(endpoint) = sledteam_vocal {
                    for server in &mut servers {
                        server.addr.clone_from(&endpoint.host);
                        server.port = endpoint.port;
                    }
                }

                let servers = if !server_args.is_empty() {
                    // Connect only to servers that match at least one of the given patterns
                    servers
                        .into_iter()
                        .filter(|s| server_args.iter().any(|arg| s.addr.contains(arg)))
                        .collect()
                } else {
                    servers
                };
                run(servers, defaults, config_path, log_dir, sledteam_session)
            }
        }
    }
}

const DEBUG_LOG_FILE: &str = "tiny_debug_logs.txt";

fn run(
    servers: Vec<config::Server<String>>,
    defaults: config::Defaults,
    config_path: PathBuf,
    log_dir: Option<PathBuf>,
    sledteam_session: Option<sledteam_session::SledteamSession>,
) {
    let debug_log_file = match log_dir.as_ref() {
        Some(log_dir) => {
            let mut log_dir = log_dir.clone();
            log_dir.push(DEBUG_LOG_FILE);
            log_dir
        }
        None => DEBUG_LOG_FILE.into(),
    };
    debug_logging::init(debug_log_file);

    // One task for each client to handle IRC events
    // One task for TUI events
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();

    local.block_on(&runtime, async move {
        // Create TUI task
        let (tui, rcv_tui_ev) = TUI::run(config_path.clone());
        tui.set_command_completions(command_metadata::sledteam_commands());
        tui.draw();

        // Create logger
        let report_logger_error = {
            let tui_clone = tui.clone();
            Box::new(move |err: String| {
                // Somehwat hacky -- only tab we have is "mentions" so we show the error there
                tui_clone.add_client_err_msg(
                    &format!("Logger error: {err}"),
                    &MsgTarget::Server { serv: "mentions" },
                )
            })
        };
        let logger: Option<Logger> =
            log_dir.and_then(|log_dir| match Logger::new(log_dir, report_logger_error) {
                Err(LoggerInitError::CouldNotCreateDir { dir_path, err }) => {
                    tui.add_client_err_msg(
                        &format!("Could not create log directory {dir_path:?}: {err}"),
                        &MsgTarget::Server { serv: "mentions" },
                    );
                    tui.draw();
                    None
                }
                Ok(logger) => {
                    // Create "mentions" log file manually -- the tab is already created in the TUI so
                    // we won't be creating a "mentions" file in the logger without this.
                    logger.new_server_tab("mentions");
                    Some(logger)
                }
            });

        let tui = UI::new(tui, logger, sledteam_session.clone().unwrap_or_default());

        let mut clients: Vec<Client> = Vec::with_capacity(servers.len());

        for server in servers.iter().cloned() {
            if !server.autoconnect {
                continue;
            }

            tui.new_server_tab(&server.addr, server.alias);

            let tls = server.tls;
            let sasl_auth = server.sasl_auth.and_then(|sasl| -> Option<SASLAuth> {
                match sasl.try_into() {
                    Ok(sasl) => Some(sasl),
                    Err(e) => {
                        tui.add_client_err_msg(&e, &MsgTarget::Server { serv: &server.addr });
                        None
                    }
                }
            });

            let server_info = ServerInfo {
                addr: server.addr,
                port: server.port,
                tls,
                pass: server.pass,
                user: server.user,
                realname: server.realname,
                nicks: server.nicks,
                auto_join: session_autojoin(&server.join, sledteam_session.as_ref()),
                nickserv_ident: server.nickserv_ident,
                sasl_auth,
            };

            let (client, rcv_conn_ev) = Client::new(server_info);

            let tui_clone = tui.clone();
            let client_clone = client.clone();

            // Spawn a task to handle connection events
            tokio::task::spawn_local(conn::task(rcv_conn_ev, tui_clone, Box::new(client_clone)));

            clients.push(client);
        }

        // Block on TUI task
        ui::task(defaults, tui, clients, rcv_tui_ev).await;
    });

    runtime.block_on(local);
}

fn session_autojoin(
    configured: &[libtiny_tui::config::Chan],
    session: Option<&sledteam_session::SledteamSession>,
) -> Vec<libtiny_common::ChanName> {
    session
        .map(sledteam_session::SledteamSession::channels)
        .unwrap_or_else(|| {
            configured
                .iter()
                .map(|channel| channel.name().to_owned())
                .collect()
        })
}

#[cfg(test)]
mod sledteam_launch_tests {
    use super::*;

    #[test]
    fn session_canonical_channels_replace_configured_autojoin() {
        let configured = vec![libtiny_tui::config::Chan::Name(
            libtiny_common::ChanName::new("#legacy".to_owned()),
        )];
        let session = sledteam_session::SledteamSession::parse(
            r##"{"schema_version":1,"terrain":[{"channel":"#01J00000000000000000000000","kind":"expedition","label":"camp"},{"channel":"#01J00000000000000000000001","kind":"trail","label":"Pack sled"}]}"##,
        )
        .unwrap();

        let channels = session_autojoin(&configured, Some(&session));
        assert_eq!(
            channels
                .iter()
                .map(|channel| channel.display())
                .collect::<Vec<_>>(),
            ["#01J00000000000000000000000", "#01J00000000000000000000001"]
        );
        assert!(!channels.iter().any(|channel| channel.display() == "#camp"));
    }
}

#[cfg(test)]
mod sledserv_connection_tests;

#[cfg(test)]
mod hint_tests;
