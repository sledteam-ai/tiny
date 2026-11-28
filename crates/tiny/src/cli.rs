use std::path::PathBuf;

/// Command line arguments.
#[derive(Debug)]
pub(crate) struct Args {
    /// Patterns for server names. For example, when this has strings `"foo"` and `"bar"`, we'll
    /// connect to servers whose names contain have "foo" *or* "bar". When empty we connect to all
    /// servers specified in the config file.
    pub(crate) servers: Vec<String>,

    /// Path to the config file. When not specified `config::get_config_path` is used to find the
    /// config file.
    pub(crate) config_path: Option<PathBuf>,

    /// One-launch Sledteam channel and participant snapshot encoded as JSON.
    pub(crate) sledteam_session: Option<String>,

    /// One-launch Sledteam Vocal endpoint override.
    pub(crate) sledteam_vocal: Option<VocalEndpoint>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) struct VocalEndpoint {
    pub(crate) host: String,
    pub(crate) port: u16,
}

/// Parses command line arguments and handles `--version` and `--help`.
pub(crate) fn parse() -> Args {
    let mut servers: Vec<String> = Vec::new();
    let mut config_path: Option<PathBuf> = None;
    let mut sledteam_session: Option<String> = None;
    let mut sledteam_vocal = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "-V" || arg == "--version" {
            print_version();
            std::process::exit(0);
        }

        if arg == "-h" || arg == "--help" {
            print_help();
            std::process::exit(0);
        }

        if arg == "-c" || arg == "--config" {
            match args.next() {
                Some(path) => {
                    config_path = Some(path.into());
                    continue;
                }

                None => {
                    eprintln!(
                        "Error: The argument '--config <FILE>' requires a file path but none was supplied"
                    );
                    eprintln!();
                    eprintln!("For more information try --help");
                    std::process::exit(1);
                }
            }
        }

        if arg == "--sledteam-session" {
            match args.next() {
                Some(snapshot) => {
                    sledteam_session = Some(snapshot);
                    continue;
                }
                None => {
                    eprintln!("Error: The argument '--sledteam-session <JSON>' requires a value");
                    std::process::exit(1);
                }
            }
        }

        if arg == "--sledteam-vocal" {
            match args.next().and_then(|value| parse_vocal_endpoint(&value)) {
                Some(endpoint) => {
                    sledteam_vocal = Some(endpoint);
                    continue;
                }
                None => {
                    eprintln!(
                        "Error: The argument '--sledteam-vocal <HOST:PORT>' requires a valid endpoint"
                    );
                    std::process::exit(1);
                }
            }
        }

        if arg.starts_with('-') {
            eprintln!("Error: Found argument '{arg}' which wasn't expected");
            eprintln!();
            eprintln!("For more information try --help");
            std::process::exit(1);
        }

        servers.push(arg);
    }

    Args {
        servers,
        config_path,
        sledteam_session,
        sledteam_vocal,
    }
}

fn parse_vocal_endpoint(value: &str) -> Option<VocalEndpoint> {
    let (host, port) = value.rsplit_once(':')?;
    let host = host.trim_matches(['[', ']']);
    if host.is_empty() {
        return None;
    }
    let port = port.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some(VocalEndpoint {
        host: host.to_owned(),
        port,
    })
}

fn print_version() {
    let crate_version = env!("CARGO_PKG_VERSION");
    let commit_hash = env!("GIT_HASH");
    println!("tiny {crate_version} ({commit_hash})");
}

fn print_help() {
    print_version();
    let crate_authors = env!("CARGO_PKG_AUTHORS");
    let crate_description = env!("CARGO_PKG_DESCRIPTION");
    println!(
        "\
{crate_authors}
{crate_description}

USAGE:
    tiny [OPTIONS] [servers]

ARGS:
    <servers>       Servers to connect. For example, `tiny foo bar` connects to servers whose
                    names contain \"foo\" OR \"bar\".

OPTIONS:
    -c, --config <FILE>           Use this config file
        --sledteam-session <JSON> Use a launch-time Sledteam session snapshot
        --sledteam-vocal <HOST:PORT>
                                  Override the Vocal endpoint for this launch
    -h, --help             Print help information
    -V, --version          Print version information",
    )
}

#[cfg(test)]
mod tests {
    use super::{VocalEndpoint, parse_vocal_endpoint};

    #[test]
    fn parses_an_alternate_sledteam_vocal_endpoint() {
        assert_eq!(
            parse_vocal_endpoint("127.0.0.1:17667"),
            Some(VocalEndpoint {
                host: "127.0.0.1".into(),
                port: 17667,
            })
        );
    }
}
