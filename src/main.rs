use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, bail};
use oche::config::Config;
use oche::invites::{self, NewInvite};
use oche::{AppState, db};
use tracing_subscriber::EnvFilter;

const USAGE: &str = "\
Usage: oche [--config <path>] <command>

Commands:
  serve                      Run the web server (default)
  migrate                    Run database migrations and exit
  backup                     Write a database snapshot now and exit
  simulate [options]         Dress rehearsal: fill an EMPTY database with a
                             simulated tournament and write a check report
      --participants <n>     Number of participants (default 12)
      --seed <n>             Random seed (default 2026)
      --report <path>        Report file (default simulatie-rapport.md)

Global options:
  --config <path>            Configuration file
  --db <path>                Use this database file instead of the configured one
  invite [options]           Create an invite link and print it
      --admin                The invite grants admin rights
      --uses <n>             Number of registrations allowed (default 1)
      --days <n>             Days the link stays valid (default 7)
      --note <text>          Description shown in the admin screen

The config path defaults to $OCHE_CONFIG, then ./oche.toml. Without a config
file the built-in defaults are used.";

enum Command {
    Serve,
    Migrate,
    Backup,
    Simulate {
        participants: usize,
        seed: u64,
        report: PathBuf,
    },
    Invite(NewInvite),
}

struct Args {
    config: Option<PathBuf>,
    database: Option<PathBuf>,
    command: Command,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = std::env::args().skip(1);
    let mut config = None;
    let mut database = None;
    let mut command = None;
    let mut participants = 12;
    let mut seed = 2026;
    let mut report = PathBuf::from("simulatie-rapport.md");
    let mut invite = NewInvite {
        created_by: None,
        max_uses: 1,
        valid_days: 7,
        grants_admin: false,
        note: None,
    };
    let value = |args: &mut dyn Iterator<Item = String>, flag: &str| {
        args.next().with_context(|| format!("{flag} needs a value"))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--config" => config = Some(PathBuf::from(value(&mut args, "--config")?)),
            "--db" => database = Some(PathBuf::from(value(&mut args, "--db")?)),
            "--participants" => participants = value(&mut args, "--participants")?.parse()?,
            "--seed" => seed = value(&mut args, "--seed")?.parse()?,
            "--report" => report = PathBuf::from(value(&mut args, "--report")?),
            "--admin" => invite.grants_admin = true,
            "--uses" => invite.max_uses = value(&mut args, "--uses")?.parse()?,
            "--days" => invite.valid_days = value(&mut args, "--days")?.parse()?,
            "--note" => invite.note = Some(value(&mut args, "--note")?),
            "serve" | "migrate" | "backup" | "simulate" | "invite" if command.is_none() => {
                command = Some(arg)
            }
            other => bail!("unknown argument `{other}`\n\n{USAGE}"),
        }
    }
    let command = match command.as_deref() {
        None | Some("serve") => Command::Serve,
        Some("migrate") => Command::Migrate,
        Some("backup") => Command::Backup,
        Some("simulate") => Command::Simulate {
            participants,
            seed,
            report,
        },
        Some(_) => Command::Invite(invite),
    };
    Ok(Args {
        config,
        database,
        command,
    })
}

fn load_config(path: Option<PathBuf>) -> anyhow::Result<Config> {
    let path = path.or_else(|| std::env::var_os("OCHE_CONFIG").map(PathBuf::from));
    match path {
        Some(path) => Config::load(&path),
        None => {
            let default = PathBuf::from("oche.toml");
            if default.exists() {
                Config::load(&default)
            } else {
                Ok(Config::default())
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("oche=info,tower_http=info")),
        )
        .init();

    let args = parse_args()?;
    let mut config = load_config(args.config)?;
    if let Some(database) = args.database {
        config.database_path = database;
    }
    let pool = db::connect(&config.database_path)
        .await
        .with_context(|| format!("cannot open database {}", config.database_path.display()))?;

    match args.command {
        Command::Migrate => {
            println!("Database is up to date.");
        }
        Command::Simulate {
            participants,
            seed,
            report,
        } => {
            if !(2..=500).contains(&participants) {
                bail!("--participants must be between 2 and 500");
            }
            let options = oche::simulate::Options {
                participants,
                seed,
                public_url: config.public_url.clone(),
            };
            let summary = oche::simulate::run(&pool, &options).await?;
            std::fs::write(&report, &summary.report)
                .with_context(|| format!("cannot write {}", report.display()))?;
            println!(
                "Simulated {} matches; champion: {}.",
                summary.finished_matches, summary.champion
            );
            println!("Report: {}", report.display());
            println!("Admin login for this database: {}", summary.admin_invite);
            if !summary.mismatches.is_empty() {
                for m in &summary.mismatches {
                    eprintln!("MISMATCH: {m}");
                }
                bail!(
                    "{} mismatches between engine and SQL check",
                    summary.mismatches.len()
                );
            }
            println!("Cross-check: engine and independent SQL agree.");
        }
        Command::Backup => {
            let path = oche::backup::run(&pool, &config.backup_dir(), config.backup_keep).await?;
            println!("{}", path.display());
        }
        Command::Invite(invite) => {
            let admin = invite.grants_admin;
            let token = invites::create(&pool, invite).await?;
            println!("{}/invite/{}", config.public_url, token);
            if admin {
                eprintln!("This link grants admin rights.");
            }
        }
        Command::Serve => {
            let bind = config.bind;
            let state = AppState::new(pool, config);
            oche::tasks::spawn(state.clone());
            let app = oche::router(state);
            let listener = tokio::net::TcpListener::bind(bind)
                .await
                .with_context(|| format!("cannot bind {bind}"))?;
            tracing::info!(%bind, "Oche is listening");
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(shutdown_signal())
            .await?;
        }
    }
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutting down");
}
