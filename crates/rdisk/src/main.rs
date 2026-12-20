//! rdisk desktop launcher, read-only JSON scan CLI, and agent clean commands.

mod agent_cli;
mod backend;
mod commands;
mod desktop;
mod icons;
mod update;

use rdisk_scan::{Cancellation, Options};
use std::{env, io, path::PathBuf, time::Instant};

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.is_empty() {
        desktop::main();
        return;
    }
    let notice = match args[0].to_str() {
        Some("update" | "--version" | "-V" | "--help" | "-h") => None,
        _ => Some(update::start()),
    };
    if let Err(error) = cli(args) {
        eprintln!("rdisk: {error}");
        std::process::exit(1);
    }
    if let Some(notice) = notice {
        notice.finish();
    }
}

fn cli(args: Vec<std::ffi::OsString>) -> Result<(), Box<dyn std::error::Error>> {
    match args[0].to_str() {
        Some("update") => update::run(&args[1..])?,
        Some("--version" | "-V") => println!("rdisk {}", env!("CARGO_PKG_VERSION")),
        Some("--help" | "-h") => {
            println!(
                "rdisk                         Launch the desktop app\nrdisk scan [--root PATH (default $HOME)] [--home PATH] [--stale-days 30] [--stream] [--json]\nrdisk volumes                 Print mounted volumes as JSON\nrdisk plan [--root PATH (default $HOME)] [--home PATH] [--mode quick|deep] [--select ID...] [--json]\nrdisk clean --plan PLAN_ID [--json]\nrdisk undo [--json]\nrdisk update [--check]        Update to the latest release\n\nScan and volumes are read-only. Plan, clean, and undo reuse the shared session:\nplan persists a single-use plan in the state directory, clean executes only a\npreviously issued plan id, and undo restores the last clean. Cleaning moves\nmatched paths to the Trash by default.\n\nA once-a-day update check prints a notice on stderr in interactive terminals;\nset RDISK_NO_UPDATE_CHECK=1 to disable it."
            );
        }
        Some(command @ ("plan" | "clean" | "undo")) => {
            agent_cli::run(command, args[1..].to_vec())?;
        }
        Some("volumes") if args.len() == 1 => {
            serde_json::to_writer_pretty(io::stdout().lock(), &rdisk_volumes::list()?)?
        }
        Some("scan") => {
            let mut root = None;
            let mut home = None;
            let mut stale_days = 30;
            let mut stream = false;
            let mut args = args.into_iter().skip(1);
            while let Some(arg) = args.next() {
                match arg.to_str() {
                    Some("--root") => {
                        root = Some(PathBuf::from(args.next().ok_or("--root requires a path")?))
                    }
                    Some("--home") => {
                        home = Some(PathBuf::from(args.next().ok_or("--home requires a path")?))
                    }
                    Some("--stale-days") => {
                        stale_days = args
                            .next()
                            .ok_or("--stale-days requires a number")?
                            .to_str()
                            .ok_or("invalid number")?
                            .parse()?
                    }
                    Some("--stream") => stream = true,
                    // Output is always JSON; accepted for symmetry with plan/clean/undo.
                    Some("--json") => {}
                    _ => {
                        return Err(
                            format!("unknown scan argument: {}", arg.to_string_lossy()).into()
                        );
                    }
                }
            }
            if stale_days == 0 || stale_days > 36_500 {
                return Err("--stale-days must be between 1 and 36500".into());
            }
            let home = home
                .or_else(|| root.clone())
                .or_else(|| env::var_os("HOME").map(PathBuf::from));
            let root = root
                .or_else(|| home.clone())
                .ok_or("scan requires --root PATH or HOME")?;
            let home = home.unwrap_or_else(|| root.clone());
            let mut options = Options::new(root, home);
            options.stale_days = stale_days;
            options.cargo_target = env::var_os("CARGO_TARGET_DIR")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute());
            let started = Instant::now();
            let first = std::sync::Mutex::new(None);
            let items = rdisk_scan::scan(&options, &Cancellation::default(), |event| {
                if matches!(event, rdisk_model::ScanEvent::Found(_))
                    && let Ok(mut first) = first.lock()
                    && first.is_none()
                {
                    *first = Some(started.elapsed().as_millis());
                }
                if stream {
                    let mut output = io::stdout().lock();
                    if let Err(error) = serde_json::to_writer(&mut output, &event) {
                        eprintln!("JSON output: {error}");
                    }
                    use std::io::Write;
                    let _ = output.write_all(b"\n");
                }
            })?;
            if !stream {
                serde_json::to_writer_pretty(io::stdout().lock(), &items)?;
            }
            eprintln!(
                "{} items · {} ms total · first match {:?} ms",
                items.len(),
                started.elapsed().as_millis(),
                first.into_inner().map_err(|_| "timing state poisoned")?
            );
        }
        _ => return Err("unknown command; use rdisk --help".into()),
    }
    Ok(())
}
