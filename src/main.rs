// SPDX-License-Identifier: MPL-2.0
mod dataset;
mod media;
mod parquet_io;

use std::{env, io, path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, ensure};

const USAGE: &str = "Usage: robot-failure-lens locate DATASET_DIR EPISODE";

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    ensure!(args.len() == 3 && args[0] == "locate", "{USAGE}");
    let episode = args[2]
        .to_str()
        .and_then(|arg| arg.parse::<u64>().ok())
        .context("EPISODE must be a nonnegative integer")?;
    let path = PathBuf::from(&args[1]);
    let result = dataset::locate(&path, episode)
        .with_context(|| format!("dataset {}, episode {episode}", path.display()))?;
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &result)?;
    use io::Write;
    writeln!(stdout)?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}
