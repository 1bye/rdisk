//! Newline-delimited JSON agent for macOS and Linux. Diagnostics stay on stderr.

use rdisk_model::{Request, Response};
use rdisk_scan::Cancellation;
use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};

fn main() {
    if let Err(error) = run() {
        eprintln!("rdisk-agent: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is unset")?;
    let mut state = None;
    let mut trash = None;
    let mut workers = None;
    let mut profile = false;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--serve") => {}
            Some("--profile") => profile = true,
            Some("--scan-threads") => {
                workers = Some(
                    args.next()
                        .ok_or("--scan-threads requires a number")?
                        .to_str()
                        .ok_or("invalid worker count")?
                        .parse::<usize>()?,
                )
            }
            Some("--home") => home = args.next().ok_or("--home requires a path")?.into(),
            Some("--state") => {
                state = Some(PathBuf::from(args.next().ok_or("--state requires a path")?))
            }
            Some("--trash") => {
                trash = Some(PathBuf::from(args.next().ok_or("--trash requires a path")?))
            }
            Some("--version") => {
                println!(
                    "rdisk-agent {} protocol {}",
                    env!("CARGO_PKG_VERSION"),
                    rdisk_model::PROTOCOL_VERSION
                );
                return Ok(());
            }
            _ => return Err(format!("unknown argument: {}", arg.to_string_lossy()).into()),
        }
    }
    let state = state.unwrap_or_else(|| home.join(".local/state/rdisk"));
    let trash = trash.unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            home.join(".Trash")
        } else {
            home.join(".local/share/Trash/files")
        }
    });
    let mut session = rdisk_agent::Session::new(home.clone(), state.clone(), trash)?;
    if let Some(workers) = workers {
        session.set_scan_workers(workers);
    }
    if profile {
        session.enable_profiling();
    }
    session.configure(
        Some(state.join("scan.json")),
        env::var_os("CARGO_TARGET_DIR").map(PathBuf::from),
        env::var_os("HOME")
            .and_then(|path| std::fs::canonicalize(path).ok())
            .filter(|actual| Some(actual) == std::fs::canonicalize(&home).ok().as_ref())
            .map(|_| env::temp_dir()),
    );
    if env::var_os("HOME").and_then(|path| std::fs::canonicalize(path).ok())
        == std::fs::canonicalize(&home).ok()
    {
        session.enable_tool_probes();
    }
    let current = Arc::new(Mutex::new(Cancellation::default()));
    let reader_current = Arc::clone(&current);
    let (sender, receiver) = mpsc::sync_channel(8);
    let reader = std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            // Bound untrusted wire frames before allocation.
            let mut line = String::new();
            let read = input.by_ref().take(1_048_577).read_line(&mut line);
            match read {
                Ok(0) => break,
                Ok(_) if line.len() > 1_048_576 => {
                    let _ = sender.send(Err("request exceeds 1 MiB".to_owned()));
                    break;
                }
                Ok(_) => {
                    let request = serde_json::from_str::<Request>(&line).map_err(|e| e.to_string());
                    let token = if matches!(
                        request,
                        Ok(Request::Scan { .. }
                            | Request::QuickScan { .. }
                            | Request::Refresh
                            | Request::Map { .. })
                    ) {
                        let token = Cancellation::default();
                        if let Ok(mut current) = reader_current.lock() {
                            *current = token.clone();
                        }
                        token
                    } else {
                        reader_current
                            .lock()
                            .map(|token| token.clone())
                            .unwrap_or_default()
                    };
                    if matches!(request, Ok(Request::Cancel)) {
                        // Cancellation is out of band. The active request sends the terminator.
                        token.cancel();
                        continue;
                    }
                    if sender
                        .send(request.map(|request| (request, token)))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(error) => {
                    let _ = sender.send(Err(error.to_string()));
                    break;
                }
            }
        }
        if let Ok(token) = reader_current.lock() {
            token.cancel();
        }
    });
    let output = Mutex::new(io::stdout());
    let write_error = Mutex::new(None);
    let emit = |response: Response| {
        let result = (|| -> io::Result<()> {
            let mut output = output
                .lock()
                .map_err(|_| io::Error::other("stdout poisoned"))?;
            write_response(&mut *output, &response)?;
            output.flush()
        })();
        if let Err(error) = result
            && let Ok(mut slot) = write_error.lock()
        {
            *slot = Some(error);
        }
    };
    for request in receiver {
        match request {
            Ok((request, token)) => {
                session.handle(request, &token, emit);
            }
            Err(error) => emit(Response::Error(error)),
        }
        if let Some(error) = write_error
            .lock()
            .map_err(|_| "stdout state poisoned")?
            .take()
        {
            return Err(error.into());
        }
    }
    reader.join().map_err(|_| "stdin reader panicked")?;
    Ok(())
}

fn write_response(output: &mut impl Write, response: &Response) -> io::Result<()> {
    const CHUNK: usize = 1024 * 1024;
    if matches!(response, Response::Map(rdisk_model::MapEvent::Snapshot(_))) {
        let json = serde_json::to_string(response)?;
        if json.len() > 8 * CHUNK {
            let mut remaining = json.as_str();
            while !remaining.is_empty() {
                let end = remaining.floor_char_boundary(CHUNK.min(remaining.len()));
                let (part, rest) = remaining.split_at(end);
                serde_json::to_writer(
                    &mut *output,
                    &Response::MapFragment {
                        text: part.to_owned(),
                        last: rest.is_empty(),
                    },
                )?;
                output.write_all(b"\n")?;
                remaining = rest;
            }
            return Ok(());
        }
        output.write_all(json.as_bytes())?;
    } else {
        serde_json::to_writer(&mut *output, response)?;
    }
    output.write_all(b"\n")
}
