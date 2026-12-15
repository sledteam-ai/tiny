use libtiny_client::SASLAuth as ClientSASLAuth;
use serde::{Deserialize, Deserializer};

use shellexpand::LookupError;
use std::env::VarError;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use libtiny_tui::config::Chan;

#[derive(Clone, Deserialize, Debug, PartialEq, Eq)]
#[serde(untagged, rename_all = "snake_case")]
pub(crate) enum SASLAuth<P> {
    Plain {
        /// Registered username
        username: String,
        /// Password
        password: P,
    },
    External {
        /// Path to PEM file with private key and certificate (PKCS8 format).
        /// A fingerprint of the certificate should be registered with NickServ
        pem: PathBuf,
    },
}

impl TryFrom<SASLAuth<String>> for ClientSASLAuth {
    type Error = String;

    fn try_from(sasl: SASLAuth<String>) -> Result<Self, Self::Error> {
        Ok(match sasl {
            SASLAuth::Plain { username, password } => ClientSASLAuth::Plain { username, password },
            SASLAuth::External { pem } => ClientSASLAuth::External {
                pem: std::fs::read(pem).map_err(|e| format!("Could not read PEM file: {e}"))?,
            },
        })
    }
}

#[derive(Clone, Deserialize)]
#[serde(bound(deserialize = "P: Deserialize<'de>"))]
pub(crate) struct Server<P> {
    /// Address of the server
    pub(crate) addr: String,

    /// Optional server alias to be shown in the tab line.
    #[serde(default)]
    pub(crate) alias: Option<String>,

    /// Port of the server
    pub(crate) port: u16,

    /// Use tls
    #[serde(default)]
    pub(crate) tls: bool,

    /// Server password (optional)
    #[serde(default)]
    pub(crate) pass: Option<P>,

    /// Whether to auto-connect to the server
    #[serde(default = "default_true")]
    pub(crate) autoconnect: bool,

    /// User name to be used in connection registration
    /// If it is not specified, the first nick will be used instead
    #[serde(default)]
    pub(crate) user: Option<String>,

    /// Real name to be used in connection registration
    #[serde(default = "default_realname", deserialize_with = "deser_trimmed_str")]
    pub(crate) realname: String,

    /// Nicks to try when connecting to this server. tiny tries these sequentially, and starts
    /// adding trailing underscores to the last one if none of the nicks are available.
    #[serde(default = "default_nicks", deserialize_with = "deser_trimmed_str_vec")]
    pub(crate) nicks: Vec<String>,

    /// Channels to automatically join.
    #[serde(default)]
    pub(crate) join: Vec<Chan>,

    /// NickServ identification password. Used on connecting to the server and nick change.
    pub(crate) nickserv_ident: Option<P>,

    /// Authenication method
    #[serde(rename = "sasl")]
    pub(crate) sasl_auth: Option<SASLAuth<P>>,
}

fn default_true() -> bool {
    true
}

/// Similar to `Server`, but used when connecting via the `/connect` command.
#[derive(Clone, Deserialize)]
pub(crate) struct Defaults {
    #[serde(default = "default_nicks", deserialize_with = "deser_trimmed_str_vec")]
    pub(crate) nicks: Vec<String>,
    #[serde(default = "default_realname", deserialize_with = "deser_trimmed_str")]
    pub(crate) realname: String,
    #[serde(default)]
    pub(crate) join: Vec<String>,
    #[serde(default)]
    pub(crate) tls: bool,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            nicks: default_nicks(),
            realname: default_realname(),
            join: Vec::new(),
            tls: false,
        }
    }
}

pub(crate) const DEFAULT_NICK: &str = "sledteam";
pub(crate) const DEFAULT_REALNAME: &str = "Sledteam";

fn default_nicks() -> Vec<String> {
    vec![DEFAULT_NICK.into()]
}

fn default_realname() -> String {
    DEFAULT_REALNAME.into()
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "P: Deserialize<'de>"))]
pub(crate) struct Config<P> {
    #[serde(default)]
    pub(crate) servers: Vec<Server<P>>,
    #[serde(default)]
    pub(crate) defaults: Defaults,
    pub(crate) log_dir: Option<PathBuf>,
}

fn deser_trimmed_str<'de, D>(d: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let str = String::deserialize(d)?;
    Ok(str.trim().to_owned())
}

fn deser_trimmed_str_vec<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let strs: Vec<String> = Vec::deserialize(d)?;
    Ok(strs.into_iter().map(|s| s.trim().to_owned()).collect())
}

/// A password, or a shell command to run the obtain a password. Used for password (server
/// password, SASL, NickServ) fields of `Config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PassOrCmd {
    /// Password is given directly as plain text
    Pass(String),

    /// A shell command to run to get the password
    Cmd(Vec<String>),
}

impl PassOrCmd {
    fn is_empty_cmd(&self) -> bool {
        match self {
            PassOrCmd::Cmd(cmd) => cmd.is_empty(),
            PassOrCmd::Pass(_) => false,
        }
    }
}

impl<'de> Deserialize<'de> for PassOrCmd {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Password {
            Literal(String),
            Command { command: String },
        }

        match Password::deserialize(deserializer)? {
            Password::Literal(password) => Ok(Self::Pass(password)),
            Password::Command { command } => {
                shell_words::split(&command).map(Self::Cmd).map_err(|err| {
                    D::Error::custom(format!("Unable to parse password command: {err}"))
                })
            }
        }
    }
}

fn run_command(command_name: &str, server_addr: &str, args: &[String]) -> Option<String> {
    println!(
        "Running {} command for {} (`{}`)",
        command_name,
        server_addr,
        shell_words::join(args)
    );

    assert!(!args.is_empty()); // should be checked in `validate`

    let mut cmd = Command::new(&args[0]);
    cmd.args(args[1..].iter());

    let output = match cmd.output() {
        Err(err) => {
            println!("Command failed: {err:?}");
            return None;
        }
        Ok(output) => output,
    };

    if !output.status.success() {
        print!("Command returned non-zero");
        if let Some(code) = output.status.code() {
            println!(": {code}");
        } else {
            println!();
        }
        if output.stdout.is_empty() {
            println!("stdout is empty");
        } else {
            println!("stdout:");
            println!("--------------------------------------");
            println!("{}", String::from_utf8_lossy(&output.stdout));
            println!("--------------------------------------");
        }

        if output.stderr.is_empty() {
            println!("stderr is empty");
        } else {
            println!("stderr:");
            println!("--------------------------------------");
            println!("{}", String::from_utf8_lossy(&output.stderr));
            println!("--------------------------------------");
        }

        return None;
    }

    if output.stdout.is_empty() {
        println!("Command returned zero, but stdout is empty. Aborting.");
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    Some(stdout.lines().last().unwrap().to_owned())
}

impl Config<PassOrCmd> {
    /// Returns error descriptions.
    pub(crate) fn validate(&self) -> Vec<String> {
        let mut errors = vec![];

        if self.defaults.nicks.is_empty() {
            errors.push(
                "Default nick list can't be empty, please add at least one default nick".to_owned(),
            );
        }

        if self.defaults.realname.is_empty() {
            errors.push(
                "realname can't be empty, please update 'realname' field of 'defaults'".to_owned(),
            );
        }

        for (nick_idx, nick) in self.defaults.nicks.iter().enumerate() {
            if nick.is_empty() {
                errors.push(format!("Default nick {nick_idx} is empty"));
            }
        }

        for server in &self.servers {
            if server.nicks.is_empty() {
                errors.push(format!(
                    "Nick list for server '{}' is empty, please add at least one nick",
                    server.addr
                ));
            }

            for (nick_idx, nick) in server.nicks.iter().enumerate() {
                if nick.is_empty() {
                    errors.push(format!(
                        "Nicks can't be empty, please update nick {} for '{}'",
                        nick_idx, server.addr
                    ));
                }
            }

            if server.realname.is_empty() {
                errors.push(format!(
                    "'realname' can't be empty, please update 'realname' field of '{}'",
                    server.addr
                ));
            }

            if let Some(ref pass) = server.pass
                && pass.is_empty_cmd()
            {
                errors.push(format!("Empty PASS command for '{}'", server.addr));
            }

            if let Some(ref nickserv_ident) = server.nickserv_ident
                && nickserv_ident.is_empty_cmd()
            {
                errors.push(format!(
                    "Empty NickServ password command for '{}'",
                    server.addr
                ));
            }

            if let Some(SASLAuth::Plain { password, .. }) = &server.sasl_auth
                && password.is_empty_cmd()
            {
                errors.push(format!("Empty SASL password command for '{}'", server.addr));
            }

            if let Some(SASLAuth::External { .. }) = &server.sasl_auth
                && !server.tls
            {
                errors.push(format!(
                    "TLS is not enabled for '{}', but SASL EXTERNAL authentication requires TLS. \
                     Please enable TLS for this server in the config file.",
                    server.addr
                ));
            }
        }

        errors
    }

    pub(crate) fn expand_fields(
        &mut self,
        home_dir: impl Fn() -> Option<String>,
        env_var: impl Fn(&str) -> Result<Option<String>, VarError>,
    ) -> Result<(), LookupError<VarError>> {
        for server in &mut self.servers {
            server.sasl_auth = match &mut server.sasl_auth {
                None => None,
                Some(other @ SASLAuth::Plain { .. }) => Some(other.clone()),
                Some(SASLAuth::External { pem }) => Some(SASLAuth::External {
                    pem: expand_path(pem.to_path_buf(), &home_dir, &env_var)?,
                }),
            };
        }

        self.log_dir = match &self.log_dir {
            None => None,
            Some(dir) => Some(expand_path(dir.to_path_buf(), &home_dir, &env_var)?),
        };

        Ok(())
    }

    /// Runs password commands and updates the config with plain passwords obtained from the
    /// commands.
    pub(crate) fn read_passwords(self) -> Option<Config<String>> {
        let Config {
            servers,
            defaults,
            log_dir,
        } = self;

        let mut servers_: Vec<Server<String>> = Vec::with_capacity(servers.len());

        for server in servers {
            let Server {
                addr,
                alias,
                port,
                tls,
                pass,
                autoconnect,
                user,
                realname,
                nicks,
                join,
                nickserv_ident,
                sasl_auth,
            } = server;

            let pass = match pass {
                None => None,
                Some(PassOrCmd::Pass(pass)) => Some(pass),
                Some(PassOrCmd::Cmd(cmd)) => Some(run_command("server password", &addr, &cmd)?),
            };

            let nickserv_ident = match nickserv_ident {
                None => None,
                Some(PassOrCmd::Pass(pass)) => Some(pass),
                Some(PassOrCmd::Cmd(cmd)) => Some(run_command("NickServ password", &addr, &cmd)?),
            };

            let sasl_auth = match sasl_auth {
                None => None,
                Some(SASLAuth::Plain {
                    username,
                    password: PassOrCmd::Pass(pass),
                }) => Some(SASLAuth::Plain {
                    username,
                    password: pass,
                }),
                Some(SASLAuth::Plain {
                    username,
                    password: PassOrCmd::Cmd(cmd),
                }) => {
                    let password = run_command("SASL password", &addr, &cmd)?;
                    Some(SASLAuth::Plain { username, password })
                }
                Some(SASLAuth::External { pem }) => Some(SASLAuth::External { pem }),
            };

            servers_.push(Server {
                addr,
                alias,
                port,
                tls,
                pass,
                autoconnect,
                user,
                realname,
                nicks,
                join,
                nickserv_ident,
                sasl_auth,
            });
        }

        Some(Config {
            servers: servers_,
            defaults,
            log_dir,
        })
    }
}

fn expand_path(
    path: PathBuf,
    home_dir: &impl Fn() -> Option<String>,
    env_var: &impl Fn(&str) -> Result<Option<String>, VarError>,
) -> Result<PathBuf, LookupError<VarError>> {
    let path_str = path.to_string_lossy();
    let expanded = shellexpand::full_with_context(&path_str, home_dir, env_var)?;
    Ok(PathBuf::from(expanded.as_ref()))
}

pub(crate) fn get_config_path() -> PathBuf {
    dirs::config_dir()
        .expect("Can't locate the user configuration directory")
        .join("sledteam/settings/irc.toml")
}

pub(crate) fn parse_config(
    config_path: &Path,
) -> Result<Config<PassOrCmd>, Box<dyn std::error::Error>> {
    let contents = fs::read_to_string(config_path)?;
    Ok(toml::from_str(&contents)?)
}

pub(crate) fn generate_default_config(config_path: &Path) -> io::Result<()> {
    if let Some(parent) = config_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    use std::io::Write;
    let mut file = fs::File::create_new(config_path)?;
    file.write_all(include_bytes!("../irc.toml"))?;
    println!("Created IRC settings at {}", config_path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_default_config() {
        let config: Config<PassOrCmd> = toml::from_str(include_str!("../irc.toml")).unwrap();
        assert!(config.servers.is_empty());
        assert!(config.validate().is_empty());
    }

    #[test]
    fn validation() {
        // We trim the string fields when deserializing, so `validate` doesn't consider non-empty
        // strings as empty even if they have only spaces, it assumes spaces should be trimmed
        let config = Config {
            servers: vec![Server {
                addr: "my_server".to_owned(),
                alias: None,
                port: 123,
                tls: false,
                pass: None,
                autoconnect: true,
                user: None,
                realname: "".to_owned(),
                nicks: vec!["".to_owned()],
                join: vec![],
                nickserv_ident: None,
                sasl_auth: None,
            }],
            defaults: Defaults {
                nicks: vec!["".to_owned()],
                realname: "".to_owned(),
                join: vec![],
                tls: false,
            },
            log_dir: None,
        };

        let errors = config.validate();
        assert_eq!(errors.len(), 4);

        assert_eq!(
            &errors[0],
            "realname can't be empty, please update 'realname' field of 'defaults'"
        );
        assert_eq!(&errors[1], "Default nick 0 is empty");
        assert_eq!(
            &errors[2],
            "Nicks can't be empty, please update nick 0 for 'my_server'"
        );
        assert_eq!(
            &errors[3],
            "'realname' can't be empty, please update 'realname' field of 'my_server'"
        );
    }

    #[test]
    fn parse_password_field() {
        let config: Config<PassOrCmd> = toml::from_str(
            r#"
            [[servers]]
            addr = "irc.example.org"
            port = 6697
            tls = true
            pass = "my password"
            nickserv_ident = { command = "my pass cmd" }

            [servers.sasl]
            username = "user"
            password.command = "pass show 'my password'"
            "#,
        )
        .unwrap();
        let server = &config.servers[0];
        assert_eq!(server.pass, Some(PassOrCmd::Pass("my password".into())));
        assert_eq!(
            server.nickserv_ident,
            Some(PassOrCmd::Cmd(vec![
                "my".into(),
                "pass".into(),
                "cmd".into()
            ]))
        );
        assert_eq!(
            server.sasl_auth,
            Some(SASLAuth::Plain {
                username: "user".into(),
                password: PassOrCmd::Cmd(vec!["pass".into(), "show".into(), "my password".into()]),
            })
        );
    }

    #[test]
    fn config_shell_expansion() {
        let mut config: Config<PassOrCmd> = Config {
            servers: vec![Server {
                addr: "my_server".to_owned(),
                alias: None,
                port: 123,
                tls: false,
                pass: None,
                autoconnect: true,
                user: None,
                realname: "".to_owned(),
                nicks: vec!["".to_owned()],
                join: vec![],
                nickserv_ident: None,
                sasl_auth: Some(SASLAuth::External {
                    pem: "~/a/$SASL/b".into(),
                }),
            }],
            defaults: Defaults {
                nicks: vec!["".to_owned()],
                realname: "".to_owned(),
                join: vec![],
                tls: false,
            },
            log_dir: Some("~/b/$LOG/c".into()),
        };
        config
            .expand_fields(
                || Some("/home/test".to_string()),
                |s| match s {
                    "SASL" => Ok(Some("sasl_val".to_string())),
                    "LOG" => Ok(Some("log_val".to_string())),
                    _ => Err(VarError::NotPresent),
                },
            )
            .unwrap();

        assert_eq!(
            config.servers[0].sasl_auth,
            Some(SASLAuth::External {
                pem: PathBuf::from("/home/test/a/sasl_val/b"),
            })
        );
        assert_eq!(
            config.log_dir,
            Some(PathBuf::from("/home/test/b/log_val/c"))
        );
    }

    #[test]
    fn config_shell_expansion_var_fail() {
        let mut config: Config<PassOrCmd> = Config {
            servers: vec![],
            defaults: Defaults {
                nicks: vec!["nick".to_owned()],
                realname: "real".to_owned(),
                join: vec![],
                tls: false,
            },
            log_dir: Some("~/logs/$MISSING/data".into()),
        };
        let err = config
            .expand_fields(
                || Some("/home/test".to_string()),
                |_| Err(VarError::NotPresent),
            )
            .unwrap_err();
        assert_eq!(err.var_name, "MISSING");
        assert_eq!(err.cause, VarError::NotPresent);
    }
}
