// SPDX-License-Identifier: MPL-2.0
mod audit;
mod dataset;
mod media;
mod parquet_io;
mod replay;
mod service;

use std::{
    env,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

use anyhow::{Context, Result, ensure};

const USAGE: &str = "Usage: robot-failure-lens locate DATASET_DIR EPISODE\n       robot-failure-lens audit MANIFEST ANNOTATIONS DATASETS [EVIDENCE_REVIEWS]\n       robot-failure-lens replay DATASET_DIR EPISODE\n       robot-failure-lens passwd STORE < PASSWORD_FILE\n       robot-failure-lens serve local PORT STORE WEB IMPORT_ROOT\n       robot-failure-lens serve server PORT STORE WEB HTTPS_ORIGIN";

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "serve" || s == "passwd") {
        return service::start(args);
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
    ensure!(
        args.len() == 3 && (args[0] == "locate" || args[0] == "replay"),
        "{USAGE}"
    );
    let episode = args[2]
        .to_str()
        .and_then(|arg| arg.parse::<u64>().ok())
        .context("EPISODE must be a nonnegative integer")?;
    let path = Path::new(&args[1]);
    if args[0] == "replay" {
        let bundle = replay::export(path, episode)
            .with_context(|| format!("dataset {}, episode {episode}", path.display()))?;
        return print_json(&bundle);
    }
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
