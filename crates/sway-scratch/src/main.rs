mod launch;
mod plan;

use clap::Parser;
use plan::{plan, Action, Plan, Target};
use std::error::Error;
use std::process::ExitCode;
use sway_scratch::*;
use swayipc::Connection;

fn make_plan(connection: &mut Connection, target: Target) -> Result<Plan, Box<dyn Error>> {
    let tree = connection.get_tree()?;
    // the tree has no focused node while e.g. a launcher holds the keyboard,
    // but the workspace list always knows which workspace is current
    let focused_workspace = connection
        .get_workspaces()?
        .into_iter()
        .find(|workspace| workspace.focused)
        .ok_or("focused workspace not found")?;
    Ok(plan(&tree, focused_workspace.id, target)?)
}

fn show(criteria: &Criteria, exec: &str, resize: Option<&str>) -> Result<(), Box<dyn Error>> {
    let target = match (&criteria.app_id, &criteria.class) {
        (Some(app_id), _) => Target::AppId(app_id),
        (None, Some(class)) => Target::Class(class),
        (None, None) => return Err("either --app-id or --class must be specified".into()),
    };

    let mut connection =
        Connection::new().map_err(|error| format!("could not connect to sway: {error}"))?;
    let mut plan = make_plan(&mut connection, target)?;

    // held until the window appears, so that pressing the key again doesn't start it twice
    let mut launch_lock = None;
    if plan.action == Action::Launch {
        launch_lock = launch::lock(target)?;
        if launch_lock.is_none() {
            eprintln!("sway-scratch: already starting");
            return Ok(());
        }
        // the window may have appeared just before we got the lock
        plan = make_plan(&mut connection, target)?;
        if plan.action != Action::Launch {
            return Ok(());
        }
    }

    // every command is attempted even if an earlier one fails
    connection
        .run_command(plan.to_command(exec, resize))?
        .into_iter()
        .collect::<Result<Vec<()>, _>>()?;

    if launch_lock.is_some() {
        launch::wait_for_window(&mut connection, target);
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let result = match &cli.command {
        Commands::Show {
            criteria,
            exec,
            resize,
        } => show(criteria, exec, resize.as_deref()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sway-scratch: {error}");
            ExitCode::FAILURE
        }
    }
}
