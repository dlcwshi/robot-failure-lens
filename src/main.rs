// SPDX-License-Identifier: MPL-2.0
mod audit;
mod dataset;
mod media;
mod parquet_io;

use std::{
    env,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

use anyhow::{Context, Result, ensure};

const USAGE: &str = "Usage: robot-failure-lens locate DATASET_DIR EPISODE\n       robot-failure-lens audit MANIFEST ANNOTATIONS DATASETS [EVIDENCE_REVIEWS]";

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    if matches!(args.len(), 4 | 5) && args[0] == "audit" {
        let report = audit::run(
            Path::new(&args[1]),
            Path::new(&args[2]),
            Path::new(&args[3]),
            args.get(4).map(Path::new),
        );
        return print_json(&report);
    }
    ensure!(args.len() == 3 && args[0] == "locate", "{USAGE}");
    let episode = args[2]
        .to_str()
        .and_then(|arg| arg.parse::<u64>().ok())
        .context("EPISODE must be a nonnegative integer")?;
    let path = Path::new(&args[1]);
    let result = dataset::locate(path, episode)
        .with_context(|| format!("dataset {}, episode {episode}", path.display()))?;
    print_json(&result)
}

fn print_json(result: &impl serde::Serialize) -> Result<()> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, result)?;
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
