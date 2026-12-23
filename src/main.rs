mod auth;
mod dom;
mod interactive;
mod mcp;
mod moodle;
mod quiz;
mod submit;

use anyhow::{Result, ensure};
use auth::Session;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(name = "ealps", version, about = "Unofficial eALPS Moodle client")]
struct Cli {
    /// Moodle year and faculty
    #[arg(long, default_value = "2026/t", global = true)]
    site: String,
    /// Credentials file (default: $XDG_CONFIG_HOME/ealps/env or ~/.config/ealps/env)
    #[arg(
        long,
        global = true,
        env = "EALPS_ENV_FILE",
        hide_env_values = true,
        value_name = "PATH"
    )]
    env_file: Option<PathBuf>,
    /// Ignore the session cache
    #[arg(long, global = true)]
    fresh: bool,
    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand)]
enum Auth {
    /// Authenticate and refresh the runtime cache
    Login {
        #[arg(long)]
        interactive: bool,
    },
    /// Inspect local cache lifetime without contacting Moodle
    Status,
    /// Remove this account's local session cache only
    Logout,
}

#[derive(Subcommand)]
enum Mcp {
    Serve,
}

#[derive(Subcommand)]
enum Command {
    /// Read-only local MCP server over stdio
    Mcp {
        #[command(subcommand)]
        action: Mcp,
    },
    Auth {
        #[command(subcommand)]
        action: Auth,
    },
    Courses,
    Activities {
        #[arg(long)]
        course: u64,
    },
    Assignments {
        #[arg(long)]
        course: u64,
        #[arg(long)]
        unsubmitted: bool,
    },
    Download {
        id: u64,
        #[arg(long)]
        resource: bool,
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    Verify {
        id: u64,
        #[arg(long, conflicts_with = "text_file")]
        file: Option<PathBuf>,
        #[arg(long)]
        text_file: Option<PathBuf>,
    },
    /// Submit one new PDF or UTF-8 plain text assignment
    Submit {
        id: u64,
        #[arg(required_unless_present = "text_file", conflicts_with = "text_file")]
        file: Option<PathBuf>,
        #[arg(long)]
        text_file: Option<PathBuf>,
        #[arg(long, required = true)]
        confirm: bool,
    },
    Quiz {
        #[command(subcommand)]
        action: quiz::Action,
    },
}

fn run(args: Cli) -> Result<Value> {
    if matches!(
        args.cmd,
        Command::Auth {
            action: Auth::Status | Auth::Logout
        }
    ) {
        return auth::local_auth(
            &args.site,
            args.env_file.as_deref(),
            matches!(
                args.cmd,
                Command::Auth {
                    action: Auth::Logout
                }
            ),
        );
    }
    let login = matches!(
        args.cmd,
        Command::Auth {
            action: Auth::Login { .. }
        }
    );
    let s = if matches!(
        args.cmd,
        Command::Auth {
            action: Auth::Login { interactive: true }
        }
    ) {
        Session::interactive(&args.site, args.env_file.as_deref(), false)?
    } else {
        Session::login(&args.site, args.env_file.as_deref(), args.fresh || login)?
    };
    match args.cmd {
        Command::Mcp { .. } => unreachable!(),
        Command::Auth { .. } => {
            Ok(json!({"authenticated":true,"site":args.site,"reused":s.reused}))
        }
        Command::Courses => moodle::courses(&s),
        Command::Activities { course } => moodle::activities(&s, course, false),
        Command::Assignments {
            course,
            unsubmitted,
        } => moodle::assignments(&s, course, unsubmitted),
        Command::Download {
            id,
            resource,
            out_dir,
        } => moodle::download(&s, id, resource, out_dir),
        Command::Verify {
            id,
            file,
            text_file,
        } => submit::process(&s, id, file, text_file, false),
        Command::Submit {
            id,
            file,
            text_file,
            confirm,
        } => {
            ensure!(confirm, "confirmation_required");
            submit::process(&s, id, file, text_file, true)
        }
        Command::Quiz { action } => quiz::run(&s, action),
    }
}

fn main() -> ExitCode {
    let args = Cli::parse();
    if matches!(args.cmd, Command::Mcp { .. }) {
        if args.fresh || mcp::serve(args.site, args.env_file).is_err() {
            eprintln!("MCP failed. Use ealps mcp serve without --fresh.");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    let inspect = matches!(
        args.cmd,
        Command::Verify {
            file: None,
            text_file: None,
            ..
        }
    );
    match run(args) {
        Ok(v) => {
            println!("{v:#}");
            if !inspect && v["ok"] == false {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            // Never serialize an upstream error: redirects and JS can contain credentials.
            let code = err
                .downcast_ref::<&'static str>()
                .copied()
                .unwrap_or("operation_failed");
            eprintln!("{}", json!({"error":code}));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mutations_require_confirmation() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        for line in [
            "submit 1 file.pdf",
            "submit 1 --text-file a",
            "submit 1 --confirm",
            "quiz start 1",
            "quiz save 1 --attempt 2 --answers a",
            "quiz finish 1 --attempt 2",
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("ealps").chain(line.split_whitespace()))
                    .is_err(),
                "{line}"
            );
        }
    }
}
