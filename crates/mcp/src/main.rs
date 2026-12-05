use clap::{Parser, Subcommand};
use std::error::Error;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run with an explicit scope for clients that only persist command arguments.
    Scoped {
        #[arg(long)]
        connection: String,
        #[arg(long, required = true)]
        databases: String,
        #[arg(long)]
        allow_writes: bool,
    },
}

fn install_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

fn main() -> Result<(), Box<dyn Error>> {
    if let Some(Command::Scoped {
        connection,
        databases,
        allow_writes,
    }) = Cli::parse().command
    {
        // Set the complete scope before the runtime starts any worker threads.
        std::env::set_var("RDB_MCP_SCOPE_CONNECTION_IDS", connection);
        std::env::set_var("RDB_MCP_SCOPE_DATABASES", databases);
        std::env::set_var("RDB_MCP_ALLOW_WRITES", if allow_writes { "1" } else { "0" });
    }
    install_crypto_provider();
    rdb_core::conn::set_client_id(format!("RDB {}", env!("CARGO_PKG_VERSION")));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(rdb_mcp::run())
}
