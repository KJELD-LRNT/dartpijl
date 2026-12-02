use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, bail};
use dartpijl::config::Config;
use dartpijl::invites::{self, NewInvite};
use dartpijl::{AppState, db};
use tracing_subscriber::EnvFilter;

const USAGE: &str = "\
Usage: dartpijl [--config <path>] [--db <path>] <command>

Commands:
  serve                      Run the web server (default)
  migrate                    Run database migrations and exit
  backup                     Write a database snapshot now and print its path
  restore-test [--file <f>]  Restore a snapshot (default: the newest) into a
                             scratch copy with this binary and check it. The
                             live database is not opened.
  sync [--date YYYY-MM-DD]   Fetch results and start times from DataSportsAPI
                             now (default: today and the coming days)
  create-user --name <n> --email <e> [--admin]
                             Create an account; the password is read from
                             DARTPIJL_PASSWORD or the first line of stdin
  invite [options]           Create an invite link and print it
      --admin                The invite grants admin rights
      --uses <n>             Number of registrations allowed (default 1)
      --days <n>             Days the link stays valid (default 7)
      --note <text>          Description shown in the admin screen
  simulate [options]         Dress rehearsal: fill an EMPTY database with a
                             simulated tournament and write a check report
      --participants <n>     Number of participants (default 12)
      --seed <n>             Random seed (default 2026)
      --report <path>        Report file (default simulatie-rapport.md)

Global options:
  --config <path>            Configuration file
  --db <path>                Use this database file instead of the configured one
  -V, --version              Print the version
  -h, --help                 Print this help

The config path defaults to $DARTPIJL_CONFIG, then ./dartpijl.toml. Without a config
file the built-in defaults are used.";

enum Command {
    Serve,
    Migrate,
    Backup,
    RestoreTest {
        file: Option<PathBuf>,
    },
    Sync {
        date: Option<String>,
    },
    CreateUser {
        name: Option<String>,
        email: Option<String>,
        admin: bool,
    },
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
    let mut file = None;
    let mut date = None;
    let mut name = None;
    let mut email = None;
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
            "-V" | "--version" => {
                println!("dartpijl {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--file" => file = Some(PathBuf::from(value(&mut args, "--file")?)),
            "--date" => date = Some(value(&mut args, "--date")?),
            "--name" => name = Some(value(&mut args, "--name")?),
            "--email" => email = Some(value(&mut args, "--email")?),
            // Accepted for symmetry with kwartje; the newest is the default.
            "--latest" => file = None,
            "--config" => config = Some(PathBuf::from(value(&mut args, "--config")?)),
            "--db" => database = Some(PathBuf::from(value(&mut args, "--db")?)),
            "--participants" => participants = value(&mut args, "--participants")?.parse()?,
            "--seed" => seed = value(&mut args, "--seed")?.parse()?,
            "--report" => report = PathBuf::from(value(&mut args, "--report")?),
            "--admin" => invite.grants_admin = true,
            "--uses" => invite.max_uses = value(&mut args, "--uses")?.parse()?,
            "--days" => invite.valid_days = value(&mut args, "--days")?.parse()?,
            "--note" => invite.note = Some(value(&mut args, "--note")?),
            "serve" | "migrate" | "backup" | "restore-test" | "simulate" | "sync"
            | "create-user" | "invite"
                if command.is_none() =>
            {
                command = Some(arg)
            }
            other => bail!("unknown argument `{other}`\n\n{USAGE}"),
        }
    }
    let command = match command.as_deref() {
        None | Some("serve") => Command::Serve,
        Some("migrate") => Command::Migrate,
        Some("backup") => Command::Backup,
        Some("restore-test") => Command::RestoreTest { file },
        Some("sync") => Command::Sync { date },
        Some("create-user") => Command::CreateUser {
            name,
            email,
            admin: invite.grants_admin,
        },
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
    let path = path.or_else(|| std::env::var_os("DARTPIJL_CONFIG").map(PathBuf::from));
    match path {
        Some(path) => Config::load(&path),
        None => {
            let default = PathBuf::from("dartpijl.toml");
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
    // Logs go to stderr (journald reads both); stdout is for command output
    // that scripts capture, like the path printed by `dartpijl backup`.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("dartpijl=info,tower_http=info")),
        )
        .init();

    let args = parse_args()?;
    let mut config = load_config(args.config)?;
    if let Some(database) = args.database {
        config.database_path = database;
    }
    // Only open (and migrate) the live database for commands that need it.
    if let Command::RestoreTest { file } = args.command {
        let snapshot = match file {
            Some(file) => file,
            None => dartpijl::backup::latest(&config.backup_dir())
                .await?
                .with_context(|| format!("no snapshots in {}", config.backup_dir().display()))?,
        };
        let report = dartpijl::backup::restore_test(&snapshot)
            .await
            .with_context(|| format!("restore test of {} failed", snapshot.display()))?;
        println!(
            "Hersteltest geslaagd: {} ({} gebruikers, {} teams, {}/{} partijen gespeeld, klassement van {} deelnemers herberekend).",
            snapshot.display(),
            report.users,
            report.teams,
            report.finished,
            report.matches,
            report.participants
        );
        return Ok(());
    }

    let pool = db::connect(&config.database_path)
        .await
        .with_context(|| format!("cannot open database {}", config.database_path.display()))?;

    match args.command {
        Command::RestoreTest { .. } => {}
        Command::CreateUser { name, email, admin } => {
            let name = name.context("--name is required")?;
            let email = email.context("--email is required")?;
            let password = match std::env::var("DARTPIJL_PASSWORD") {
                Ok(p) => p,
                Err(_) => {
                    let mut line = String::new();
                    std::io::stdin()
                        .read_line(&mut line)
                        .context("cannot read the password from stdin")?;
                    line.trim_end_matches(['\r', '\n']).to_owned()
                }
            };
            match dartpijl::users::create(&pool, &name, &email, &password, admin).await {
                Ok(id) => println!("{id}"),
                Err(err) => bail!("{err}"),
            }
        }
        Command::Sync { date } => {
            let key = config.sync_key().context(
                "no DataSportsAPI key: set datasportsapi_key or DARTPIJL_DATASPORTSAPI_KEY",
            )?;
            let source = dartpijl::sync::HttpSource::new(
                &config.datasportsapi_url,
                &key,
                config.datasportsapi_league,
            )?;
            let ts = dartpijl::time_util::now();
            let summary = match date {
                None => dartpijl::sync::run_once(&pool, &source, ts, true).await?,
                Some(date) => {
                    let t = dartpijl::tournament::current(&pool)
                        .await?
                        .context("no tournament")?;
                    dartpijl::sync::sync_days(&pool, &source, ts, &t, &[(date, false)]).await?
                }
            };
            println!("{summary:?}");
            if let Some(left) = dartpijl::sync::Source::remaining(&source) {
                println!("calls left today: {left}");
            }
        }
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
            let options = dartpijl::simulate::Options {
                participants,
                seed,
                public_url: config.public_url.clone(),
            };
            let summary = dartpijl::simulate::run(&pool, &options).await?;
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
            let path =
                dartpijl::backup::run(&pool, &config.backup_dir(), config.backup_keep).await?;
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
            let admin_bind = config.admin_bind;
            let state = AppState::new(pool, config);
            dartpijl::tasks::spawn(state.clone());
            let app = dartpijl::router(state);

            let listener = tokio::net::TcpListener::bind(bind)
                .await
                .with_context(|| format!("cannot bind {bind}"))?;
            tracing::info!(%bind, "Dartpijl is listening");
            let public = axum::serve(
                listener,
                app.clone()
                    .into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(shutdown_signal());

            match admin_bind {
                None => public.await?,
                Some(admin_bind) => {
                    let listener = tokio::net::TcpListener::bind(admin_bind)
                        .await
                        .with_context(|| format!("cannot bind admin listener {admin_bind}"))?;
                    tracing::info!(%admin_bind, "admin listener (for tailscale serve)");
                    let admin_app = app.layer(axum::Extension(dartpijl::net::AdminListener));
                    let admin = axum::serve(
                        listener,
                        admin_app.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(shutdown_signal());
                    let (a, b) = tokio::join!(async { public.await }, async { admin.await });
                    a?;
                    b?;
                }
            }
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
