//! Exercise the real model catalog only in an explicitly specified scratch folder.
//! Usage: cargo run -p textflow-models --example check_models -- <directory> [--verify | --offline <folder>] <model-id> ...
use anyhow::{Context, Result, ensure};
use std::{env, fs::File, path::PathBuf, time::Instant};
use textflow_models::{ModelStore, acceleration, model};

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    let dir = PathBuf::from(
        args.next()
            .context("specify a dedicated model test directory")?,
    );
    let store = ModelStore::new(dir);
    let verify = args.next_if(|a| a == "--verify").is_some();
    let offline = if !verify && args.next_if(|a| a == "--offline").is_some() {
        Some(PathBuf::from(
            args.next().context("specify the source directory")?,
        ))
    } else {
        None
    };
    let ids = args
        .map(|v| v.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    ensure!(
        !ids.is_empty(),
        "specify the model id(s) to download and verify"
    );
    let mut fails = 0;
    for id in &ids {
        let started = Instant::now();
        println!("Start {id}");
        let mut next = 0;
        let result = (|| -> Result<PathBuf> {
            if !verify {
                store.install(
                    id,
                    offline.as_deref(),
                    &mut |p| {
                        if p.done >= next {
                            println!("{} {} {}/{}", id, p.file, p.done, p.total);
                            next += 64 * 1024 * 1024;
                        }
                    },
                    &|| false,
                )?;
            }
            if id == acceleration::ID {
                let runtime = acceleration::verified_runtime(&store)?;
                for asset in &model(id)?.files {
                    let library = runtime.onnxruntime.with_file_name(&asset.name);
                    ensure!(library.is_absolute() && library.is_file());
                    ensure!(
                        File::options().write(true).open(library).is_err(),
                        "runtime file writable while in use"
                    );
                }
            } else {
                let inputs = store.load_verified(id)?;
                for file in &model(id)?.files {
                    ensure!(inputs[&file.name].len() as u64 == file.size);
                }
            }
            store.path(id)
        })();
        match result {
            Ok(path) => println!(
                "verified {} in {:.2}s",
                path.display(),
                started.elapsed().as_secs_f64()
            ),
            Err(e) => {
                fails += 1;
                eprintln!("{id} {e:#}");
            }
        }
    }
    ensure!(fails == 0, "{fails} model(s) failed");
    Ok(())
}
