use clap::Parser;
use ovp_mcp::McpServer;
use std::io;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "ovp-mcp", about = "OVP Studio MCP stdio server")]
struct Args {
    /// Follow the open Studio project. Ask the local reviewer for access in Studio.
    #[arg(long, conflicts_with_all = ["project", "pairing_id", "ephemeral_agent", "confirm_pairing"])]
    stdio: bool,
    /// Path to project directory containing project.json
    #[arg(long, required_unless_present = "stdio")]
    project: Option<PathBuf>,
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
    // A legacy environment default must not pin automatic mode to a project.
    use clap::{CommandFactory, FromArgMatches};
    let mut cmd = Args::command();
    if std::env::args_os().any(|arg| arg == "--stdio") {
        cmd = cmd.mut_arg("pairing_id", |arg| arg.env(None::<&str>));
    }
    let args = Args::from_arg_matches(&cmd.get_matches()).unwrap_or_else(|e| e.exit());
    if args.stdio {
        #[cfg(target_os = "macos")]
        {
            if let Err(e) = ovp_mcp::studio::serve_stdio(io::stdin().lock(), io::stdout().lock()) {
                eprintln!("ovp-mcp stdio: {e}");
                std::process::exit(6);
            }
            return;
        }
        #[cfg(not(target_os = "macos"))]
        {
            eprintln!("Automatic discovery requires the native Mac editor. Use --project here.");
            std::process::exit(2);
        }
    }
    let project = args.project.expect("required by clap");
    let mut srv = match ovp_session::journal_path(&project)
        .and_then(|db| McpServer::open(&project, db, None))
    {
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
            if io::stdin().read_line(&mut challenge).is_err()
                || srv.session.confirm_pairing(&id, &challenge).is_err()
            {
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
