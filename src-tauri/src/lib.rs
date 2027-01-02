mod agent;
mod artifacts;
mod chat;
mod companion;
mod db;
mod executor;
mod experts;
mod git;
mod gitlab;
mod knowledge;
mod kpis;
mod updater;
mod mcp;
mod model;
mod pipeline;
mod power;
mod recipe_yaml;
mod recipes;
mod repos;
mod run;
mod session;
mod settings;
mod template;

use tauri::Manager;

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            // Open (and migrate) the SQLite database in the per-app data dir,
            // then stash the connection as managed state for commands to use.
            let data_dir = app.path().app_data_dir()?;
            let conn = db::init(&data_dir)?;
            // Any run left mid-flight by a previous exit lost its driver; retire
            // it to `interrupted` and remember which ones to auto-resume.
            // Adopt the old single `repo_path` as the first registered repo, then
            // backfill legacy experts/knowledge into it. (multi-repo)
            let _ = repos::ensure_seeded(&conn);
            let _ = repos::backfill(&conn);
            let interrupted = session::mark_interrupted(&conn)?;
            let auto_resume = settings::get(&conn, "auto_resume")
                .map(|v| v != "false")
                .unwrap_or(true);
            let mcp_enabled = settings::get(&conn, "mcp_enabled")
                .map(|v| v != "false")
                .unwrap_or(true);
            let mcp_port = settings::get(&conn, "mcp_port")
                .and_then(|v| v.parse::<u16>().ok())
                .unwrap_or(mcp::DEFAULT_PORT);
            // Move any legacy top-level recipes into the seeded repo's subfolder,
            // then load each repo's recipes so they're runnable without a manual
            // reload. (multi-repo 2b)
            let recipes_dir = settings::get(&conn, "recipes_dir")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| data_dir.join("recipes"));
            recipes::migrate_to_subfolders(&conn, &recipes_dir);
            let _ = recipes::import_all(&conn, &recipes_dir);
            app.manage(db::Db(std::sync::Mutex::new(conn)));
            app.manage(run::Cancels::default());
            app.manage(run::Waits::default());
            app.manage(run::Steers::default());
            app.manage(run::AgentLocks::default());
            app.manage(chat::ChatCancels::default());
            // Crash recovery: pick up the just-interrupted runs where they left
            // off (fine-grained resume), unless the user disabled it.
            if auto_resume {
                let handle = app.handle().clone();
                for id in interrupted {
                    let _ = run::resume_session(handle.clone(), id);
                }
            }
            // Localhost MCP server so Claude Code can drive the app (unless off).
            if mcp_enabled {
                mcp::start(app.handle().clone(), mcp_port);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            greet,
            db::db_health,
            pipeline::create_pipeline,
            pipeline::list_pipelines,
            pipeline::get_pipeline,
            pipeline::update_pipeline,
            pipeline::delete_pipeline,
            template::create_issue_pipeline,
            recipes::default_recipes_dir,
            recipes::export_pipeline,
            recipes::import_recipes,
            recipes::scaffold_recipes,
            run::run_pipeline,
            run::launch_batch,
            run::stop_session,
            run::continue_session,
            run::resume_session,
            run::rerun_from,
            run::steer_session,
            session::list_sessions,
            session::get_session,
            session::read_step_log,
            session::read_artifact,
            session::read_artifact_b64,
            session::cleanup_worktree,
            session::prune_session,
            session::rename_session,
            kpis::global_kpis,
            updater::check_update,
            updater::install_update,
            session::delete_session,
            session::open_in_editor,
            chat::create_chat_session,
            chat::get_chat,
            chat::send_chat_message,
            chat::list_chat_messages,
            chat::send_checkpoint_message,
            chat::stop_chat,
            agent::check_claude,
            gitlab::set_gitlab_token,
            gitlab::clear_gitlab_token,
            gitlab::gitlab_status,
            gitlab::test_gitlab,
            gitlab::list_gitlab_issues,
            gitlab::get_mr_status,
            gitlab::babysit_mr,
            knowledge::add_knowledge,
            knowledge::list_knowledge,
            knowledge::update_knowledge,
            knowledge::delete_knowledge,
            knowledge::list_knowledge_projects,
            experts::list_experts,
            experts::save_expert,
            experts::delete_expert,
            companion::companion_get,
            companion::train_stat,
            companion::rename_companion,
            settings::get_setting,
            settings::set_setting,
            repos::list_repos,
            repos::add_repo,
            repos::rename_repo,
            repos::remove_repo,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
