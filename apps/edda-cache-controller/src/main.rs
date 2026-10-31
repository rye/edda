use anyhow::{Context, Result, ensure};
use clap::Parser;
use edda_cache::http::InterestClient;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::{fs::File, io::Read, net::SocketAddr, path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(about = "Private bounded cache demand and policy controller")]
struct Args {
    #[arg(long, default_value = "edda-dev")]
    database: String,
    #[arg(long, default_value = "127.0.0.1:8736")]
    bind: SocketAddr,
    #[arg(long)]
    demand_token_file: PathBuf,
    #[arg(long, default_value = "local-mcp")]
    principal_id: String,
    #[arg(long, requires = "interest_token_file")]
    interest_server: Option<String>,
    #[arg(long, requires = "interest_server")]
    interest_token_file: Option<PathBuf>,
    #[arg(long)]
    allow_loopback_http: bool,
    #[arg(long,default_value_t=5,value_parser=clap::value_parser!(u32).range(1..=60))]
    tick_seconds: u32,
    /// Explicit isolated development bypass; production requires a verified service login.
    #[arg(long)]
    allow_operator_credentials_for_development: bool,
}
fn secret(path: PathBuf) -> Result<String> {
    let mut raw = String::new();
    File::open(path)?.take(4097).read_to_string(&mut raw)?;
    ensure!(raw.len() <= 4096, "service credential file exceeds limit");
    let token = raw.trim();
    ensure!(
        (24..=4096).contains(&token.len()) && !token.chars().any(char::is_control),
        "invalid bounded service credential"
    );
    Ok(token.into())
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        args.bind.ip().is_loopback(),
        "initial controller binds to loopback; protected remote transport requires the deployment implementation"
    );
    ensure!(
        !["postgres", "template0", "template1"].contains(&args.database.as_str()),
        "use a dedicated Edda database"
    );
    let token = secret(args.demand_token_file)?;
    let client = if let Some(server) = args.interest_server {
        let interest_token = secret(
            args.interest_token_file
                .context("missing interest credential")?,
        )?;
        ensure!(
            interest_token != token,
            "interest and demand credentials must be independent"
        );
        Some(InterestClient::new(
            &server,
            interest_token,
            args.allow_loopback_http,
        )?)
    } else {
        None
    };
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_millis(500))
        .connect_with(
            PgConnectOptions::new()
                .database(&args.database)
                .application_name("edda-cache-controller")
                .options([("search_path", "pg_catalog,public")]),
        )
        .await?;
    if !args.allow_operator_credentials_for_development {
        edda_runtime::verify_cache_service(&mut *pool.acquire().await?).await?;
    }
    let (policy, _) = edda_cache::read_policy(&mut *pool.acquire().await?).await?;
    let scope = edda_cache::AuthScope::authenticated(args.principal_id, policy.commander_id)?;
    let app = edda_cache::http::router(pool.clone(), scope, &token).await?;
    let (shutdown, stopped) = tokio::sync::watch::channel(false);
    let mut background_stop = stopped.clone();
    let background_pool = pool.clone();
    let background = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(u64::from(args.tick_seconds)));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _=background_stop.changed()=>break,
                _=interval.tick()=>{
                    let pass=async {
                        if let Some(client)=&client {match client.read().await {
                            Ok(interest)=>{edda_cache::update_interest(&mut *background_pool.acquire().await?,&interest).await?;},
                            Err(_)=>eprintln!("cache_interest_poll_unavailable"),
                        }}
                        let result=edda_cache::tick(&mut *background_pool.acquire().await?).await?;
                        eprintln!("{}",serde_json::to_string(&result)?);Ok::<_,anyhow::Error>(())
                    };
                    tokio::select! {_=background_stop.changed()=>break,result=pass=>if result.is_err(){eprintln!("cache_policy_pass_unavailable");}}
                }
            }
        }
    });
    let listener = tokio::net::TcpListener::bind(args.bind).await?;
    eprintln!(
        "cache_controller development={} bind={}",
        args.allow_operator_credentials_for_development,
        listener.local_addr()?
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown.send_replace(true);
        })
        .await?;
    let _ = tokio::time::timeout(Duration::from_secs(5), background).await;
    pool.close().await;
    Ok(())
}
