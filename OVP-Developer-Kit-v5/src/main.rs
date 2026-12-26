use clap::{Parser, Subcommand};
use ovp_sdk::*;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

#[derive(Parser)]
#[command(
    version,
    about = "Open Video Project validator and offline editing tools"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Check JSON schema and timeline semantics. Media isn't required.
    Validate {
        /// Project file or directory containing project.json.
        #[arg(required_unless_present = "package")]
        project: Option<PathBuf>,
        /// Verify a collected package directory: index binding, chunks,
        /// snapshot equality and media hashes.
        #[arg(long, value_name = "DIRECTORY", conflicts_with = "project")]
        package: Option<PathBuf>,
    },
    /// Write a new V5 snapshot, retaining V4 source and media locators.
    Upgrade { project: PathBuf, out: PathBuf },
    /// Apply a transaction in memory, writing a new document only if valid.
    Apply {
        project: PathBuf,
        transaction: PathBuf,
        out: PathBuf,
    },
    /// Compare two projects and report semantic changes as JSON without writing files.
    Diff { base: PathBuf, other: PathBuf },
    /// Exit 2 with structured conflicts, leaving the output path untouched.
    Merge {
        base: PathBuf,
        ours: PathBuf,
        theirs: PathBuf,
        out: PathBuf,
    },
    /// Build or refresh content-addressed sequence indexes for a V5 project.
    Index { directory: PathBuf },
    /// Read one sequence from a current, verified segment index.
    Sequence { directory: PathBuf, id: String },
}
fn run(cmd: Command) -> OvpResult<Value> {
    let p = match cmd {
        Command::Validate { project, package } => match (project, package) {
            (Some(_), Some(_)) => {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "pass a project or --package, not both",
                ))
            }
            (None, Some(dir)) => return Ok(validate_package(&dir)?),
            (Some(project), None) => read(&project)?,
            (None, None) => {
                return Err(OvpError::new(
                    ErrorCode::InvalidInput,
                    "pass a project path or --package <directory>",
                ))
            }
        },
        Command::Upgrade { project, out } => {
            let p = upgrade(&read(&project)?)?;
            write_new(&out, &p)?;
            p
        }
        Command::Apply {
            project,
            transaction,
            out,
        } => {
            let text = fs::read_to_string(transaction)
                .map_err(|e| OvpError::new(ErrorCode::IoFailure, e.to_string()))?;
            let raw = format::parse_strict_json(&text)?;
            ovp_domain::reducer::validate_transaction_value(&raw)?;
            let tx = serde_json::from_value(raw)
                .map_err(|e| OvpError::new(ErrorCode::SchemaInvalid, e.to_string()))?;
            let p = edit(&read(&project)?, &tx)?;
            write_new(&out, &p)?;
            p
        }
        Command::Diff { base, other } => {
            return Ok(json!({"changes":semantic::diff(&read(&base)?,&read(&other)?)?}))
        }
        Command::Merge {
            base,
            ours,
            theirs,
            out,
        } => {
            let result = semantic::merge(&read(&base)?, &read(&ours)?, &read(&theirs)?)?;
            if let Some(p) = result.project {
                write_new(&out, &p)?;
                p
            } else {
                return Ok(json!({"conflicts":result.conflicts}));
            }
        }
        Command::Index { directory } => return Ok(index_segments(&directory)?),
        Command::Sequence { directory, id } => {
            return Ok(json!(segments::load_current_sequence(&directory, &id)?))
        }
    };
    Ok(
        json!({"valid":true,"projectId":p.project_id,"revision":p.revision,"schemaVersion":p.schema_version,"digest":format::digest_serialize(&p)?}),
    )
}
fn main() {
    match run(Args::parse().command) {
        Ok(value) => {
            println!("{value}");
            if value.get("conflicts").is_some() {
                std::process::exit(2);
            }
        }
        Err(err) => {
            eprintln!("{}", json!({"error":err}));
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_package_flag_parses() {
        let args = Args::try_parse_from(["ovp-check", "validate", "--package", "Pkg.ovp"]).unwrap();
        assert!(matches!(
            args.command,
            Command::Validate {
                package: Some(_),
                project: None
            }
        ));
    }
}
