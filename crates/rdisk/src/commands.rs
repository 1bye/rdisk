//! Typed Rake schemas and handlers all dispatch through the same authoritative session.

use crate::backend::Backend;
use rake::prelude::*;
use rdisk_model::{CleanPlan, CleanReport, Item, Request, Response, ScanMode, Volume};
use std::{path::PathBuf, sync::Arc};

#[rake::data(schema)]
#[derive(rake::Command)]
#[command(id="volumes.list",output=Vec<Volume>,capability=Headless)]
struct Volumes {}

#[rake::data(schema)]
#[derive(rake::Command)]
#[command(id="scan.start",output=Vec<Item>,capability=Headless)]
#[serde(deny_unknown_fields)]
struct Scan {
    volume: PathBuf,
    #[serde(default)]
    mode: ScanMode,
}

#[rake::data(schema)]
#[derive(rake::Command)]
#[command(id="scan.results",output=Vec<Item>,capability=Headless)]
struct Results {}

#[rake::data(schema)]
#[derive(rake::Command)]
#[command(id="selection.set",output=bool,capability=Headless)]
#[serde(deny_unknown_fields)]
struct Select {
    ids: Vec<String>,
    on: bool,
}

#[rake::data(schema)]
#[derive(rake::Command)]
#[command(id="clean.plan",output=CleanPlan,capability=Headless)]
struct Plan {}

#[rake::data(schema)]
#[derive(rake::Command)]
#[command(id="clean.run",output=CleanReport,capability=Headless)]
#[serde(deny_unknown_fields)]
struct Clean {
    plan_id: String,
}

#[rake::data(schema)]
#[derive(rake::Command)]
#[command(id="clean.undo",output=CleanReport,capability=Headless)]
struct Undo {}

fn backend(context: &rake::control::CommandContext) -> Result<Arc<Backend>, CommandError> {
    context
        .services
        .get::<Arc<Backend>>()
        .map(|value| Arc::clone(&value))
        .map_err(|e| CommandError::Failed(e.to_string()))
}

async fn request(backend: Arc<Backend>, request: Request) -> Result<Vec<Response>, CommandError> {
    blocking::unblock(move || {
        let host = backend.snapshot().host;
        backend.request(&host, request)
    })
    .await
    .map_err(|e| CommandError::Failed(e.to_string()))
}

pub(crate) fn register() -> Result<Commands, CommandError> {
    let commands = Commands::new();
    commands.register::<Volumes, _, _>(|_, context| async move {
        let replies = request(backend(&context)?, Request::Volumes).await?;
        replies
            .into_iter()
            .find_map(|r| {
                if let Response::Volumes(v) = r {
                    Some(v)
                } else {
                    None
                }
            })
            .ok_or_else(|| CommandError::Failed("missing volumes response".into()))
    })?;
    commands.register::<Scan, _, _>(|args, context| async move {
        let backend = backend(&context)?;
        blocking::unblock(move || {
            let snapshot = backend.snapshot();
            let host = snapshot.host;
            let name = snapshot
                .hosts
                .get(&host)
                .and_then(|host| {
                    host.volumes
                        .iter()
                        .find(|volume| volume.mount == args.volume)
                })
                .map_or_else(
                    || args.volume.display().to_string(),
                    |volume| volume.name.clone(),
                );
            backend.scan(host, args.volume, name, args.mode)?;
            Ok::<_, std::io::Error>(backend.snapshot().items)
        })
        .await
        .map_err(|e| CommandError::Failed(e.to_string()))
    })?;
    commands.register::<Results, _, _>(|_, context| async move {
        Ok(backend(&context)?.snapshot().items)
    })?;
    commands.register::<Select, _, _>(|args, context| async move {
        request(
            backend(&context)?,
            Request::Selection {
                ids: args.ids,
                on: args.on,
            },
        )
        .await?;
        Ok(true)
    })?;
    commands.register::<Plan, _, _>(|_, context| async move {
        request(backend(&context)?, Request::Plan)
            .await?
            .into_iter()
            .find_map(|r| {
                if let Response::Plan(p) = r {
                    Some(p)
                } else {
                    None
                }
            })
            .ok_or_else(|| CommandError::Failed("missing plan response".into()))
    })?;
    commands.register::<Clean, _, _>(|args, context| async move {
        clean_reply(
            request(
                backend(&context)?,
                Request::Clean {
                    plan_id: args.plan_id,
                },
            )
            .await?,
        )
    })?;
    commands.register::<Undo, _, _>(|_, context| async move {
        clean_reply(request(backend(&context)?, Request::Undo).await?)
    })?;
    Ok(commands)
}

fn clean_reply(replies: Vec<Response>) -> Result<CleanReport, CommandError> {
    replies
        .into_iter()
        .find_map(|r| {
            if let Response::Clean(r) = r {
                Some(r)
            } else {
                None
            }
        })
        .ok_or_else(|| CommandError::Failed("missing cleanup response".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_agent_command_has_a_schema_and_clean_requires_a_plan_id() {
        let commands = register().expect("unique command registration");
        let descriptors = commands.descriptors();
        assert_eq!(descriptors.len(), 7);
        let clean = descriptors
            .iter()
            .find(|d| d.id == "clean.run")
            .expect("clean descriptor");
        assert_eq!(
            clean.arguments["required"],
            rake::serde_json::json!(["plan_id"])
        );
        assert_eq!(clean.arguments["additionalProperties"], false);
        assert!(descriptors.iter().all(|d| d.result.is_object()));
    }
}
