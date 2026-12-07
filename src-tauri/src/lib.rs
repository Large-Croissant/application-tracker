mod backup;
mod commands;
mod db;
mod models;
mod secrets;
mod sync;

use backup::{
    backup_get_days, backup_list, backup_now, backup_set_days, export_csv, reveal_backup_folder,
};
use commands::{
    add_correspondence, add_event, add_prepared_answer, add_reference, add_resume,
    create_application, delete_application, delete_applications, delete_correspondence,
    delete_event,
    delete_prepared_answer, delete_reference, delete_resume, delete_sample_data,
    convert_email_notes, import_applications, import_duplicate_report, list_all_events, list_applications,
    list_correspondence, list_events, list_prepared_answers, list_profile, list_references,
    list_resumes, reorder_profile, seed_sample_data, set_profile, update_application,
    update_correspondence, update_prepared_answer, update_reference, update_resume,
};
use db::DbState;
use sync::{
    sync_change_passphrase, sync_check_cloud, sync_complete_connect, sync_cycle,
    sync_disable_encryption, sync_disconnect, sync_get_info, sync_lock, sync_save_settings,
    sync_set_remember, sync_setup_encryption, sync_start_connect, sync_unlock,
    sync_verify_passphrase, SyncState,
};
use tauri::{Manager, RunEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let app_data_dir = app.path().app_data_dir()?;
            match db::open_db(&app_data_dir) {
                Ok(conn) => {
                    app.manage(DbState(std::sync::Mutex::new(conn)));
                }
                // A silent panic would leave the user with a window that never
                // appears and no idea why. Say what failed and where the file is.
                Err(e) => {
                    let db_path = app_data_dir.join("jobtracker.db");
                    app.dialog()
                        .message(format!(
                            "JobTracker couldn't open its database.\n\n{e}\n\nDatabase: {}\n\n\
                             If another copy of JobTracker is already running, close it and start \
                             again. Otherwise the file may be damaged — the daily backups in the \
                             same folder can replace it.",
                            db_path.display()
                        ))
                        .title("JobTracker can't start")
                        .kind(MessageDialogKind::Error)
                        .blocking_show();
                    std::process::exit(1);
                }
            }
            app.manage(SyncState::new());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_applications,
            create_application,
            update_application,
            delete_application,
            delete_applications,
            list_events,
            list_all_events,
            seed_sample_data,
            delete_sample_data,
            import_applications,
            import_duplicate_report,
            convert_email_notes,
            reorder_profile,
            add_event,
            delete_event,
            list_correspondence,
            add_correspondence,
            update_correspondence,
            delete_correspondence,
            list_profile,
            set_profile,
            list_references,
            add_reference,
            update_reference,
            delete_reference,
            list_prepared_answers,
            add_prepared_answer,
            update_prepared_answer,
            delete_prepared_answer,
            list_resumes,
            add_resume,
            update_resume,
            delete_resume,
            sync_get_info,
            sync_save_settings,
            sync_start_connect,
            sync_complete_connect,
            sync_disconnect,
            sync_cycle,
            sync_setup_encryption,
            sync_unlock,
            sync_lock,
            sync_set_remember,
            sync_change_passphrase,
            sync_disable_encryption,
            sync_check_cloud,
            sync_verify_passphrase,
            backup_now,
            backup_list,
            backup_get_days,
            backup_set_days,
            reveal_backup_folder,
            export_csv,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let RunEvent::ExitRequested { .. } = event {
                // Local backup first (instant, works offline), then upload.
                backup::auto_backup_on_exit(app);
                sync::auto_push_on_exit(app);
            }
        });
}
