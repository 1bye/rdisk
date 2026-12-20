//! Agent-facing clean commands over the shared session: plan, clean, and undo.
//!
//! `plan` scans and persists a single-use plan in the state directory; `clean`
//! claims it by id in a separate process; `undo` restores the last clean.

use rdisk_agent::Session;
use rdisk_model::{CleanAction, CleanPlan, CleanReport, Request, Response, Tool};
use rdisk_scan::Cancellation;
use std::{env, ffi::OsString, fs, io, iter::Peekable, path::PathBuf, sync::Mutex};

type Args = Peekable<std::vec::IntoIter<OsString>>;
type Extra<'a> = dyn FnMut(&str, &mut Args) -> Result<bool, Box<dyn std::error::Error>> + 'a;

pub(crate) fn run(command: &str, args: Vec<OsString>) -> Result<(), Box<dyn std::error::Error>> {
    if args
        .iter()
        .any(|arg| matches!(arg.to_str(), Some("--help" | "-h")))
    {
        print!("{USAGE}");
        return Ok(());
    }
    match command {
        "plan" => plan(args),
        "clean" => clean(args),
        "undo" => undo(args),
        _ => Err(format!("unknown command: {command}").into()),
    }
}

const USAGE: &str = "\
rdisk plan [--root PATH (default home)] [--home PATH] [--mode quick|deep] [--select ID...] [--stale-days N] [--json]
    Scan, then print and persist a single-use clean plan.
rdisk clean --plan PLAN_ID [--json]
    Execute a previously issued, still-valid plan. Paths are never accepted here.
rdisk undo [--json]
    Restore the last clean from the undo journal.

Shared flags: --home PATH (default $HOME), --state DIR (default <home>/.local/state/rdisk),
--trash DIR (default <home>/.Trash or <home>/.local/share/Trash/files), --json.
";

fn take(args: &mut Args, flag: &str) -> Result<OsString, Box<dyn std::error::Error>> {
    args.next()
        .ok_or_else(|| format!("{flag} requires a value").into())
}

fn path_arg(args: &mut Args, flag: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(PathBuf::from(take(args, flag)?))
}

struct SessionFlags {
    home: Option<PathBuf>,
    state: Option<PathBuf>,
    trash: Option<PathBuf>,
    json: bool,
}

/// Parses the flags shared by plan, clean, and undo; `extra` handles command-specific flags.
fn session_flags(
    args: &mut Args,
    extra: &mut Extra<'_>,
) -> Result<SessionFlags, Box<dyn std::error::Error>> {
    let mut flags = SessionFlags {
        home: None,
        state: None,
        trash: None,
        json: false,
    };
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            return Err(format!("invalid argument: {}", arg.to_string_lossy()).into());
        };
        match text {
            "--home" => flags.home = Some(path_arg(args, "--home")?),
            "--state" => flags.state = Some(path_arg(args, "--state")?),
            "--trash" => flags.trash = Some(path_arg(args, "--trash")?),
            "--json" => flags.json = true,
            _ if extra(text, args)? => {}
            _ => return Err(format!("unknown argument: {text}").into()),
        }
    }
    Ok(flags)
}

fn open_session(flags: &SessionFlags) -> Result<Session, Box<dyn std::error::Error>> {
    let home = flags
        .home
        .clone()
        .or_else(|| env::var_os("HOME").map(PathBuf::from))
        .ok_or("--home or HOME is required")?;
    let home = fs::canonicalize(home)?;
    let state = match &flags.state {
        Some(path) => std::path::absolute(path)?,
        None => home.join(".local/state/rdisk"),
    };
    let trash = match &flags.trash {
        Some(path) => std::path::absolute(path)?,
        None => {
            if cfg!(target_os = "macos") {
                home.join(".Trash")
            } else {
                home.join(".local/share/Trash/files")
            }
        }
    };
    let mut session = Session::new(home.clone(), state.clone(), trash)?;
    session.configure(
        Some(state.join("scan.json")),
        env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute()),
        env::var_os("HOME")
            .and_then(|path| fs::canonicalize(path).ok())
            .filter(|actual| *actual == home)
            .map(|_| env::temp_dir()),
    );
    if env::var_os("HOME")
        .and_then(|path| fs::canonicalize(path).ok())
        .is_some_and(|actual| actual == home)
    {
        session.enable_tool_probes();
    }
    Ok(session)
}

/// Runs one request and returns its responses, or the session's error message.
fn call(session: &mut Session, request: Request) -> Result<Vec<Response>, String> {
    let replies = Mutex::new(Vec::new());
    session.handle(request, &Cancellation::default(), |response| {
        replies.lock().expect("responses").push(response);
    });
    let replies = replies.into_inner().expect("responses");
    if let Some(error) = replies.iter().find_map(|response| match response {
        Response::Error(error) => Some(error.clone()),
        _ => None,
    }) {
        return Err(error);
    }
    Ok(replies)
}

fn call_io(session: &mut Session, request: Request) -> io::Result<Vec<Response>> {
    call(session, request).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

fn only<T>(responses: Vec<Response>, extract: impl Fn(Response) -> Option<T>) -> io::Result<T> {
    responses
        .into_iter()
        .find_map(extract)
        .ok_or_else(|| io::Error::other("session returned no result"))
}

fn action_label(action: &CleanAction) -> String {
    match action {
        CleanAction::Inspect => "inspect".into(),
        CleanAction::Trash => "trash".into(),
        CleanAction::Tool(tool) => match tool {
            Tool::Uv => "uv",
            Tool::Pnpm => "pnpm",
            Tool::Docker => "docker",
            Tool::Simulators(_) => "simulators",
            Tool::Rustup(_) => "rustup",
            Tool::Worktree => "worktree",
        }
        .into(),
    }
}

fn print_plan(plan: &CleanPlan) {
    println!("plan_id: {}", plan.id);
    println!("root: {}", plan.root.display());
    println!("eligible: {} items · {}", plan.items.len(), plan.bytes);
    const SHOWN: usize = 20;
    let mut items: Vec<_> = plan.items.iter().collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    for item in items.iter().take(SHOWN) {
        println!(
            "  {:<10} {:>10}  {}",
            action_label(&item.action),
            item.bytes,
            item.path.display()
        );
    }
    if items.len() > SHOWN {
        println!(
            "  … {} more (use --json for the full plan)",
            items.len() - SHOWN
        );
    }
    if !plan.skipped.is_empty() {
        println!("skipped:");
        for skipped in &plan.skipped {
            println!("  {} — {}", skipped.path.display(), skipped.reason);
        }
    }
    println!("run: rdisk clean --plan {}", plan.id);
}

fn print_report(report: &CleanReport) {
    println!(
        "{}: {} completed · trashed {} · freed {}",
        if report.restored { "undo" } else { "clean" },
        report.completed.len(),
        report.trashed,
        report.freed
    );
    for path in &report.completed {
        println!("  ok    {}", path.display());
    }
    for skipped in &report.skipped {
        println!("  skip  {} — {}", skipped.path.display(), skipped.reason);
    }
    println!("undo available: {}", report.undo_available);
}

fn print_json(value: &impl serde::Serialize) -> Result<(), Box<dyn std::error::Error>> {
    serde_json::to_writer_pretty(io::stdout().lock(), value)?;
    println!();
    Ok(())
}

fn plan(args: Vec<OsString>) -> Result<(), Box<dyn std::error::Error>> {
    let mut args = args.into_iter().peekable();
    let mut root = None;
    let mut mode = "deep".to_owned();
    let mut stale_days = 30u32;
    let mut selects = Vec::new();
    let flags = session_flags(&mut args, &mut |flag, args| {
        match flag {
            "--root" => root = Some(path_arg(args, "--root")?),
            "--mode" => {
                mode = take(args, "--mode")?.to_string_lossy().into_owned();
                if !matches!(mode.as_str(), "quick" | "deep") {
                    return Err("--mode must be quick or deep".into());
                }
            }
            "--stale-days" => {
                stale_days = take(args, "--stale-days")?
                    .to_str()
                    .ok_or("invalid number")?
                    .parse()?;
            }
            "--select" => {
                let mut found = false;
                while let Some(next) = args.peek() {
                    if next.to_str().is_some_and(|text| text.starts_with('-')) {
                        break;
                    }
                    selects.push(args.next().expect("peeked").to_string_lossy().into_owned());
                    found = true;
                }
                if !found {
                    return Err("--select requires at least one item id".into());
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if stale_days == 0 || stale_days > 36_500 {
        return Err("--stale-days must be between 1 and 36500".into());
    }
    let root = match root {
        Some(root) => root,
        None => flags
            .home
            .clone()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .ok_or("plan requires --root PATH or HOME")?,
    };
    let mut session = open_session(&flags)?;
    let request = if mode == "quick" {
        Request::QuickScan { root, stale_days }
    } else {
        Request::Scan { root, stale_days }
    };
    call_io(&mut session, request)?;
    if !selects.is_empty() {
        call_io(
            &mut session,
            Request::Selection {
                ids: selects,
                on: true,
            },
        )?;
    }
    let plan = only(
        call_io(&mut session, Request::Plan)?,
        |response| match response {
            Response::Plan(plan) => Some(plan),
            _ => None,
        },
    )?;
    if flags.json {
        print_json(&plan)?;
    } else {
        print_plan(&plan);
    }
    Ok(())
}

fn clean(args: Vec<OsString>) -> Result<(), Box<dyn std::error::Error>> {
    let mut args = args.into_iter().peekable();
    let mut plan_id = None;
    let flags = session_flags(&mut args, &mut |flag, args| {
        if flag == "--plan" {
            plan_id = Some(take(args, "--plan")?.to_string_lossy().into_owned());
            Ok(true)
        } else {
            Ok(false)
        }
    })?;
    let plan_id = plan_id.ok_or("clean requires --plan PLAN_ID")?;
    let mut session = open_session(&flags)?;
    session.adopt_plan(&plan_id)?;
    let report = only(
        call_io(&mut session, Request::Clean { plan_id })?,
        |response| match response {
            Response::Clean(report) => Some(report),
            _ => None,
        },
    )?;
    if flags.json {
        print_json(&report)?;
    } else {
        print_report(&report);
    }
    Ok(())
}

fn undo(args: Vec<OsString>) -> Result<(), Box<dyn std::error::Error>> {
    let mut args = args.into_iter().peekable();
    let flags = session_flags(&mut args, &mut |_, _| Ok(false))?;
    let mut session = open_session(&flags)?;
    let report = only(
        call_io(&mut session, Request::Undo)?,
        |response| match response {
            Response::Clean(report) => Some(report),
            _ => None,
        },
    )?;
    if flags.json {
        print_json(&report)?;
    } else {
        print_report(&report);
    }
    Ok(())
}
