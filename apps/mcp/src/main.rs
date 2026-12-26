use clap::Parser;
use ovp_mcp::McpServer;
use std::io;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "ovp-mcp", about = "OVP v4 JSON-RPC 2.0 MCP stdio server")]
struct Args {
    /// Path to project directory containing project.json
    #[arg(long)]
    project: PathBuf,
    /// Reference to a confirmed grant in this user's OS credential vault.
    #[arg(long, env = "OVP_PAIRING_ID", conflicts_with = "ephemeral_agent")]
    pairing_id: Option<String>,
    /// Read the one-time challenge from stdin, activate the pairing and exit.
    #[arg(long, requires = "pairing_id")]
    confirm_pairing: bool,
    /// Bind this transport to an ephemeral, unprivileged agent
    #[arg(long)]
    ephemeral_agent: Option<String>,
}

fn main() {
    let args = Args::parse();
    let mut srv = match ovp_session::journal_path(&args.project)
        .and_then(|db| McpServer::open(&args.project, db, None)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ovp-mcp init failed: {e}");
            std::process::exit(e.code.cli_exit_code());
        }
    };
    if let Some(id) = args.pairing_id {
        if args.confirm_pairing {
            eprintln!("Enter the challenge shown in the project’s pairing window");
            let mut challenge = String::new();
            if io::stdin().read_line(&mut challenge).is_err() ||
                srv.session.confirm_pairing(&id, &challenge).is_err() {
                eprintln!("Pairing failed. Check the code and its five-minute expiry.");
                std::process::exit(2);
            }
            eprintln!("Pairing confirmed.");
            return;
        }
        if let Err(e) = srv.use_pairing(&id) {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
    if let Some(actor) = args.ephemeral_agent {
        if let Err(e) = srv.use_ephemeral_agent(actor) {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    if let Err(e) = srv.serve_stdio(stdin.lock(), stdout.lock()) {
        eprintln!("ovp-mcp io error: {e}");
        std::process::exit(6);
    }
}
