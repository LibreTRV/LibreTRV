//! The `trvd` command line.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::config::DEFAULT_CONFIG_PATH;

/// LibreTRV server daemon: AuthServer, world instances and the admin socket.
#[derive(Debug, Parser)]
#[command(name = "trvd", version = concat!(env!("CARGO_PKG_VERSION"), " (LibreTRV)"))]
pub struct Cli {
    /// Configuration file.
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        default_value = DEFAULT_CONFIG_PATH
    )]
    pub config: PathBuf,

    /// What to do instead of running the server.
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Check the configuration, the install fingerprint, the protocol profile, the key digests
    /// and the store path; print a summary without secrets; exit non-zero on any problem.
    CheckConfig,
    /// Write a content pack: a mini-install of only what trvd reads from the configured install,
    /// for a small machine's disk. It is game content: keep it to yourself.
    ContentPack {
        /// The new folder, or an empty one, outside the install.
        #[arg(long, value_name = "DIR")]
        out: PathBuf,
    },
    /// trvd's own accounts (auth.mode libre).
    #[command(subcommand)]
    Auth(AuthCommand),
    /// Put every player back to the start: characters, items, money, progress, cornerstones,
    /// friends, clubs and names go, logins stay. Only while trvd does not run; the database is
    /// copied first. Without --yes it only says how much would go.
    ResetPlayers {
        /// Do it.
        #[arg(long)]
        yes: bool,
    },
    /// Write a checked copy of the database, whether trvd runs or not, into a folder of its own
    /// beside the other backups; print the database's path and the copy's (`./libretrv update`).
    Backup {
        /// The folder's name.
        #[arg(long, value_name = "NAME")]
        into: PathBuf,
        /// How many copies stay there, the newest.
        #[arg(long, value_name = "N", default_value_t = 3)]
        keep: u16,
    },
    /// The releases of the client that players start (launcher.client; `./libretrv client`).
    #[command(subcommand)]
    Client(ClientCommand),
}

/// `trvd client` commands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ClientCommand {
    /// Hold an unpacked release against its key and put it into the served folder; print its
    /// version.
    Install {
        /// The folder that client.tar was unpacked into.
        #[arg(long, value_name = "DIR")]
        from: PathBuf,
        /// launcher.client.folder.
        #[arg(long, value_name = "DIR")]
        into: PathBuf,
        /// launcher.client.key.
        #[arg(long, value_name = "HEX")]
        key: String,
    },
    /// Read GitHub's answer to /releases/latest from standard input; print the release's version
    /// and the address of its client.tar.
    Newest,
}

/// `trvd auth` commands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum AuthCommand {
    /// Write the ticket signing key into auth.secrets_dir (mode 0600); an existing key is kept.
    Init {
        /// Write a new key over an existing one: every ticket issued under the old one stops
        /// logging in.
        #[arg(long)]
        force: bool,
    },
    /// Write the players' launch kit (the launch scripts, libre-server.cfg and the key
    /// exchange's server.pem) into a folder.
    Kit {
        /// The folder, made when missing.
        #[arg(long, value_name = "DIR")]
        out: PathBuf,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn command_line_forms() {
        Cli::command().debug_assert();
        let cli = Cli::try_parse_from(["trvd"]).unwrap();
        assert_eq!(cli.config, PathBuf::from(DEFAULT_CONFIG_PATH));
        assert_eq!(cli.command, None);
        let cli = Cli::try_parse_from(["trvd", "--config", "/x.yaml"]).unwrap();
        assert_eq!(cli.config, PathBuf::from("/x.yaml"));
        for args in [
            &["trvd", "check-config", "--config", "/y.yaml"][..],
            &["trvd", "--config", "/y.yaml", "check-config"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(cli.command, Some(Command::CheckConfig));
            assert_eq!(cli.config, PathBuf::from("/y.yaml"));
        }
        let cli = Cli::try_parse_from(["trvd", "content-pack", "--out", "/p"]).unwrap();
        let out = PathBuf::from("/p");
        assert_eq!(cli.command, Some(Command::ContentPack { out }));
        let cli = Cli::try_parse_from(["trvd", "auth", "init", "--force"]).unwrap();
        let init = AuthCommand::Init { force: true };
        assert_eq!(cli.command, Some(Command::Auth(init)));
    }
}
