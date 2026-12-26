//! Offline only. A descriptor is trusted input and never read from the working DB.
use clap::{Parser, Subcommand};
use mako_runtime::{log, node};
use std::{fs::File, io::Write, path::PathBuf};

#[derive(Parser)]
#[command(
    about = "Enroll or rebuild one stopped replica against its existing local or Raft journal"
)]
struct Cli {
    #[arg(long)]
    config: PathBuf,
    /// Use this replica's loopback S3 simulator for enrollment or as the rebuild destination.
    #[arg(long, value_name = "PORT/BUCKET/PREFIX")]
    s3_sim: Option<sto_rocksdb::Simulator>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Verify a stopped, checkpointed database and save its trusted recovery identity.
    Enroll { identity: PathBuf },
    /// Never replace the source. A new working generation is created at DESTINATION.
    Rebuild {
        identity: PathBuf,
        destination: PathBuf,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let config: node::Config = mako_runtime::configuration::read(cli.config)?;
    match cli.action {
        Action::Enroll { identity } => {
            let path = std::path::absolute(identity)?;
            let placement = match cli.s3_sim {
                None => sto_rocksdb::Placement::Local,
                Some(base) => {
                    sto_rocksdb::Placement::Simulation(node::simulation_scope(&config, base)?)
                }
            };
            let token = log::recovery_identity_with_placement(&config, placement)?;
            let bytes = serde_json::to_vec_pretty(&token)?;
            let mut file = File::create_new(&path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            File::open(path.parent().ok_or("missing parent")?)?.sync_all()?;
            println!("Saved verified recovery identity to {}", path.display());
        }
        Action::Rebuild {
            identity,
            destination,
        } => {
            let token = serde_json::from_reader(File::open(identity)?)?;
            let cut = match cli.s3_sim {
                None => log::rebuild(&config, &token, &destination)?,
                Some(base) => node::rebuild_s3(&config, &token, &destination, base)?,
            };
            println!(
                "Rebuilt {} through committed index {} term {}",
                destination.display(),
                cut.index,
                cut.term
            );
        }
    }
    Ok(())
}
