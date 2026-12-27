//! iPixly — Tauri 2 + Svelte backend (ТЗ §6, §9).
//! Thin shell: state and commands live in `state`/`commands`, all logic in
//! ipixly-core. No data is invented here; the UI reads the real catalog.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod embedded_date_commands;
#[cfg(windows)] mod uninstall_data;
mod library_search;
mod cleanup;
#[cfg(windows)] mod cleanup_trash;
mod cleanup_delete;
mod recovery_commands;
mod archive_preview;
mod folder_browse;
mod apple_cover_cache;
mod video_preview;
mod native_player;
mod native_player_commands;
#[cfg(windows)] mod decoder_provision;
#[cfg(windows)] mod app_update;
mod wpd_delete_capability;
mod lan_interfaces;
mod album_commands;
mod importer;
mod tray_queue;
mod mini;
mod state;
#[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))] mod cloud_sync_runtime;
#[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))] mod cloud_sync_scheduler;
#[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))] mod cloud_sync_commands;
#[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-rendition-gallery"))] mod cloud_rendition_gallery;
mod usb; mod usb_session; mod live_identity; mod apple_photo_acquisition;
#[cfg(windows)] mod wifi_apple_probe;
#[cfg(windows)] mod wifi_apple_daemon_guard;
#[cfg(windows)] mod apple_components;
#[cfg(windows)] mod apple_auto;
#[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-owner-handoff"))] mod cloud_owner_commands;

use std::sync::Mutex;
use tauri::{Emitter, Manager};

fn main() {
    #[cfg(all(windows, debug_assertions))]
    if std::env::args_os().skip(1).collect::<Vec<_>>() == [std::ffi::OsString::from("--diagnose-apple-wifi-usb")] {
        std::process::exit(wifi_apple_probe::lan::diagnose_usb_wifi());
    }
    #[cfg(windows)]
    match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [flag] if flag == "--check-apple-components" => std::process::exit(apple_components::run(false)),
        [flag] if flag == "--setup-apple-components" => std::process::exit(apple_components::run(true)),
        _ => {}
    }
    #[cfg(windows)]
    if std::env::args_os().skip(1).collect::<Vec<_>>() == [std::ffi::OsString::from("--ipixly-update-helper")] {
        std::process::exit(app_update::run_update_helper());
    }
    #[cfg(windows)]
    {
        let args:Vec<_>=std::env::args_os().skip(1).collect();
        if args.first().is_some_and(|a|a=="--thumbnail-worker"){
            std::process::exit(native_player::run_thumbnail_worker(&args[1..]));
        }
    }
    #[cfg(windows)]
    if std::env::args_os().skip(1).collect::<Vec<_>>() == [std::ffi::OsString::from("--purge-app-data")] {
        std::process::exit(uninstall_data::run());
    }
    #[cfg(windows)]
    if std::env::args_os().skip(1).collect::<Vec<_>>() == [std::ffi::OsString::from("--remove-pinned-decoder")] {
        std::process::exit(uninstall_data::remove_pinned_decoder());
    }
    let background = mini::requested();
    if background && !mini::enabled() { return; }
    let activation = match mini::Activation::register(background) {
        Ok(Some(activation)) => Some(activation),
        Ok(None) => return,
        Err(_) => None, // The existing installation lock remains authoritative.
    };
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Mutex::new(state::AppState::default()))
        .manage(usb_session::UsbSessionState::default())
        .manage(apple_auto::AutoState::default())
        .manage(video_preview::ArchiveVideoState::default())
        .manage(cleanup::CleanupState::default())
        .manage(cleanup_delete::LibraryDeleteState::default())
        .manage(cleanup_delete::TrashPurgeState::default())
        .setup(move |app| {
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-owner-handoff"))]
            app.manage(cloud_owner_commands::CloudOwnerState::default());
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
            app.manage(cloud_sync_runtime::CloudSyncRuntime::default());
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
            app.manage(cloud_sync_scheduler::CloudScheduler::default());
            let opened=(||->Result<(),String>{
                commands::initialize_install_data(app.handle())?;
                let config=commands::prepare_config_layout(app.handle())?;
                let remembered = config.manual_archives();
                let selected = config.last_archive()?.map(|path|commands::open_install_archive(app.handle(),std::path::PathBuf::from(path))).transpose();
                // Keep the other approved queues available if the last
                // selected archive or its drive is temporarily unavailable.
                config.commit()?;
                let background = commands::restore_manual_archives(
                    app.handle(), remembered, selected.as_ref().ok().and_then(|a|a.as_ref()).map(|a|a.root.as_path()),
                );
                let state = app.state::<Mutex<state::AppState>>();
                state.lock().map_err(|_| "Не удалось открыть медиатеку")?.background = background;
                if let Some(archive) = selected? {
                    let importer = commands::spawn_archive_worker(app.handle(), &archive, true)?;
                    let mut current = state.lock().map_err(|_| "Не удалось открыть медиатеку")?;
                    current.select_manual_archive(archive, importer);
                }
                Ok(())
            })();
            let _ = tray_queue::setup(app.handle());
            if !background || !tray_queue::can_hide(app.handle()) {
                mini::show_main(app.handle())?;
            }
            if let Some(activation) = &activation {
                activation.listen(app.handle());
            }
            if let Err(error)=opened {
                if let Ok(mut state)=app.state::<Mutex<state::AppState>>().lock(){
                    state.startup_error=Some(error.clone());
                }
                // The current renderer may be from an earlier frontend build: show
                // explicit native failure as well as the durable ConfigDto error.
                use tauri_plugin_dialog::DialogExt;
                if app.get_webview_window("main").is_some() {
                    app.dialog().message(error).title("iPixly — данные не открыты").show(|_|{});
                }
            }
            apple_auto::start(app.handle().clone());
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))]
            cloud_sync_commands::start(app.handle().clone());
            Ok(())
        })

        .on_window_event(|window,event| {
            if window.label()!="main"{return}
            if let tauri::WindowEvent::CloseRequested{api,..}=event {
                // X / Alt+F4 / custom titlebar close all retain the current
                // archive worker and autoimport. Never hide without a usable
                // tray; on setup failure, request the same guarded full exit.
                api.prevent_close();
                native_player_commands::stop_all_on_main();
                let app=window.app_handle();
                if tray_queue::can_hide(app){
                    if window.hide().is_err(){let _=window.show();}
                }else{tray_queue::request_close(app);}
                return;
            }
            if matches!(event,tauri::WindowEvent::Destroyed){window.state::<apple_auto::AutoState>().stop();}
            if matches!(event,tauri::WindowEvent::Destroyed)||window.is_minimized().unwrap_or(false){
                native_player_commands::stop_all_on_main();
            }
        })
        .on_tray_icon_event(|app,event| {
            use tauri::tray::{TrayIconEvent,MouseButton,MouseButtonState};
            if matches!(event,TrayIconEvent::Click{button:MouseButton::Left,button_state:MouseButtonState::Up,..}){
                tray_queue::open(app);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            mini::mini_startup,
            mini::mini_set_startup,
            recovery_commands::recover_archive,
            archive_preview::archive_thumbnails,
            video_preview::archive_video_open,
            native_player_commands::native_video_available,
            decoder_provision::decoder_bootstrap_status,
            decoder_provision::provision_official_decoder,
            decoder_provision::provision_decoder_zip,
            app_update::check_update,
            app_update::download_update,
            app_update::update_install_readiness,
            app_update::install_update,
            native_player_commands::native_video_open,
            native_player_commands::native_usb_video_open,
            native_player_commands::native_video_resize,
            native_player_commands::native_video_action,
            native_player_commands::native_video_status,
            native_player_commands::native_video_stop,
            video_preview::archive_video_external_open,
            video_preview::archive_video_close,
            wpd_delete_capability::usb_delete_capability,
            commands::set_archive,
            commands::pick_folder,
            commands::import_folder,
            commands::usb_devices,
            commands::usb_open_apple_devices,
            commands::usb_setup_apple_devices,
            commands::usb_folders,
            commands::usb_scan,
            commands::usb_gallery,
            lan_interfaces::apple_auto_interfaces,
            apple_auto::apple_auto_status,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-owner-handoff",not(feature="experimental-cloud-sync-app")))] cloud_owner_commands::cloud_owner_begin,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))] cloud_sync_commands::cloud_sync_status,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-rendition-gallery"))] cloud_rendition_gallery::list_rendition_gallery,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-rendition-gallery"))] cloud_rendition_gallery::rendition_gallery_preview,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))] cloud_sync_commands::cloud_sync_connect,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))] cloud_sync_commands::cloud_sync_action,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-sync-app"))] cloud_sync_commands::cloud_sync_queue,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-owner-handoff",not(feature="experimental-cloud-sync-app")))] cloud_owner_commands::cloud_owner_status,
            #[cfg(all(windows,target_pointer_width="64",feature="experimental-cloud-owner-handoff",not(feature="experimental-cloud-sync-app")))] cloud_owner_commands::cloud_owner_cancel,
            apple_auto::apple_auto_enroll,
            apple_auto::apple_auto_set_enabled,
            apple_auto::apple_auto_sync_now,
            apple_auto::apple_auto_pause,
            apple_auto::apple_auto_resume,
            apple_auto::apple_auto_cancel_pass,
            apple_auto::apple_auto_open_setup,
            usb_session::usb_scan_start,
            usb_session::usb_scan_poll,
            usb_session::usb_scan_cancel,
            usb_session::usb_preview_open,
            usb_session::usb_preview_compatible,
            usb_session::usb_live_preview_open,
            usb_session::usb_preview_close,
            commands::usb_thumbnails,
            commands::usb_enqueue,
            commands::get_import_status,
            commands::retry_job,
            commands::list_library,
            commands::get_browse_status,
            commands::refresh_folder_browse,
            commands::reindex_live_page,
            embedded_date_commands::recover_embedded_dates_page,
            album_commands::list_local_albums,
            album_commands::list_apple_face_crops,
            album_commands::list_apple_locations,
            album_commands::list_apple_media_subtypes,
            album_commands::list_apple_album_hierarchy,
            album_commands::create_local_album,
            album_commands::rename_local_album,
            album_commands::delete_local_album,
            album_commands::add_local_album_assets,
            album_commands::remove_local_album_assets,
            album_commands::list_local_album_items,
            album_commands::list_local_collection_items,
            commands::search,
            cleanup::cleanup_start,
            cleanup::cleanup_poll,
            cleanup::cleanup_cancel,
            cleanup_delete::cleanup_remove,
            cleanup_delete::library_delete_prepare,
            cleanup_delete::library_delete_commit,
            cleanup_delete::cleanup_trash_list,
            cleanup_delete::cleanup_trash_thumbnails,
            cleanup_delete::cleanup_restore,
        cleanup_delete::cleanup_purge_prepare,
        cleanup_delete::cleanup_purge_commit,
            commands::favorite,
            commands::hide,
            commands::get_jobs,
            commands::get_jobs_page,
            commands::archive_completed_jobs,
            commands::get_queue_summary,
            commands::get_manual_queue_summary,
            commands::background_manual_queues,
            commands::background_manual_action,
            commands::get_manual_jobs_page,
            commands::archive_completed_manual_jobs,
            commands::pause_queue,
            commands::cancel_queue,
            commands::resume_queue,
            commands::cleanup_failed,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
