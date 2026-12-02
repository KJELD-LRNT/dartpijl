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
    Invite(NewInvite),
}

struct Args {
    config: Option<PathBuf>,
    command: Command,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = std::env::args().skip(1);
    let mut config = None;
    let mut command = None;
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
            "--admin" => invite.grants_admin = true,
            "--uses" => invite.max_uses = value(&mut args, "--uses")?.parse()?,
            "--days" => invite.valid_days = value(&mut args, "--days")?.parse()?,
            "--note" => invite.note = Some(value(&mut args, "--note")?),
            "serve" | "migrate" | "backup" | "invite" if command.is_none() => command = Some(arg),
            other => bail!("unknown argument `{other}`\n\n{USAGE}"),
        }
    }
    let command = match command.as_deref() {
        None | Some("serve") => Command::Serve,
        Some("migrate") => Command::Migrate,
        Some("backup") => Command::Backup,
        Some(_) => Command::Invite(invite),
    };
    Ok(Args { config, command })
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
    let config = load_config(args.config)?;
    let pool = db::connect(&config.database_path)
        .await
        .with_context(|| format!("cannot open database {}", config.database_path.display()))?;

    match args.command {
        Command::Migrate => {
            println!("Database is up to date.");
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
