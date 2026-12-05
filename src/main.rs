//! imapx - a minimal, agent friendly IMAP CLI.

mod cli;
mod connection;
mod message;
mod ops;
mod output;
mod utf7;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::{Cli, Command, ConfigCommand};
use crate::connection::Connection;
use crate::ops::MutateOptions;
use imapx::config::{self, Account, Security};
use imapx::credentials;
use imapx::error::classify;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let debug = args.iter().any(|arg| arg == "--debug");
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(err) => {
            let informational = matches!(
                err.kind(),
                clap::error::ErrorKind::DisplayHelp
                    | clap::error::ErrorKind::DisplayVersion
                    | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            );
            let _ = err.print();
            return ExitCode::from(if informational { 0 } else { 1 });
        }
    };
    if !debug {
        // A panic in the IMAP client means the protocol stream went out of
        // sync; report it as a server error instead of a stack trace.
        std::panic::set_hook(Box::new(|_| {}));
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(cli)));

    match result {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(err)) => {
            let (code, message) = classify(&err);
            eprintln!("imapx: {message}");
            ExitCode::from(code)
        }
        Err(_) => {
            eprintln!(
                "imapx: protocol error: the IMAP stream lost sync (server sent an unusual reply); \
                 nothing was changed on the last command"
            );
            ExitCode::from(5)
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    let config_path = config::resolve_path(cli.config.as_deref());

    // `config path` and `config example` work without a config file or network.
    if let Command::Config(args) = &cli.command {
        match &args.command {
            ConfigCommand::Path => {
                println!("{}", config_path.display());
                return Ok(());
            }
            ConfigCommand::Example => {
                print!("{}", example_config());
                return Ok(());
            }
            ConfigCommand::Check => {}
        }
    }

    let config = config::load(&config_path)?;
    let (account_name, account) = config.account(cli.account.as_deref())?;
    let password = credentials::resolve(account_name, &account.auth)?;

    let mut connection = Connection::open(account_name, account, &password)?;
    if cli.debug {
        eprintln!(
            "imapx: connected to {}:{} as {} ({})",
            account.host,
            account.port,
            account.username,
            security_label(account.security)
        );
    }

    let options = MutateOptions {
        dry_run: cli.dry_run,
        yes: cli.yes,
    };
    let result = dispatch(
        &cli.command,
        &mut connection,
        account_name,
        account,
        options,
    );
    connection.close();
    result
}

fn dispatch(
    command: &Command,
    connection: &mut Connection,
    account_name: &str,
    account: &Account,
    options: MutateOptions,
) -> anyhow::Result<()> {
    let capabilities = connection.capabilities;
    match command {
        Command::Folders(args) => ops::folders(connection.client(), args)?,
        Command::List(args) => ops::list(connection.client(), args)?,
        Command::Show(args) => ops::show(connection.client(), args)?,
        Command::Mark(args) => ops::mark(connection.client(), args, options)?,
        Command::Rm(args) => ops::rm(connection.client(), capabilities, account, args, options)?,
        Command::Move(args) => {
            ops::move_messages(connection.client(), capabilities, args, options)?
        }
        Command::Config(args) => match &args.command {
            ConfigCommand::Check => {
                ops::config_check(connection.client(), capabilities, account_name, account)?
            }
            ConfigCommand::Path | ConfigCommand::Example => {
                unreachable!("handled before connecting")
            }
        },
    }
    Ok(())
}

fn security_label(security: Security) -> &'static str {
    match security {
        Security::Tls => "tls",
        Security::Starttls => "starttls",
        Security::Plain => "plain",
    }
}

fn example_config() -> String {
    r#"# ~/.config/imapx/config.toml   (chmod 600)
default_account = "main"

[accounts.main]
host     = "imap.example.com"
port     = 993
username = "me@example.com"
# security     = "tls"      # "tls" (993) | "starttls" (143) | "plain"
# trash        = "Trash"    # autodetected when omitted
# timeout_secs = 20

[accounts.main.auth]
env = "IMAPX_PASSWORD_MAIN"
# or: command = "security find-generic-password -w -s imap-main -a me@example.com"

# optional: SMTP settings for `smtpx send`
# [accounts.main.smtp]
# host     = "smtp.example.com"
# port     = 587
# security = "starttls"      # "tls" (465) | "starttls" (587) | "plain"
# username = "me@example.com"  # optional, defaults to the account username
# password defaults to the account credentials above
"#
    .to_string()
}
