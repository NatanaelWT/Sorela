// Built only with --features ui-test. This uses a temporary database, never
// starts other applications, and never enables the clipboard or usage monitor.
use super::*;
use slint::Model;

fn click(ui: &MainWindow, x: f32, y: f32) {
    click_window(ui.window(), x, y);
}
fn click_window(window: &slint::Window, x: f32, y: f32) {
    use slint::platform::{PointerEventButton, WindowEvent as E};
    let position = slint::LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    for event in [
        E::PointerMoved { position },
        E::PointerPressed { position, button },
        E::PointerReleased { position, button },
    ] {
        window.dispatch_event(event);
    }
}
fn snapshot_win(w: &slint::Window, name: &str) {
    let frame = w.take_snapshot().unwrap();
    let path =
        std::path::PathBuf::from(std::env::var_os("RK_SHOTS").unwrap()).join(format!("{name}.png"));
    let file = std::fs::File::create(path).unwrap();
    let mut encoder =
        png::Encoder::new(std::io::BufWriter::new(file), frame.width(), frame.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(frame.as_bytes())
        .unwrap();
}
fn snapshot(ui: &MainWindow, name: &str) {
    snapshot_win(ui.window(), name);
}
pub fn exercise(ui: &MainWindow, island_ui: &IslandWindow, state: &Rc<RefCell<App>>) -> Timer {
    let timer = Timer::default();
    let ui = ui.clone_strong();
    let island_ui = island_ui.clone_strong();
    let state = state.clone();
    state.borrow_mut().prefs.ai.endpoint = "http://localhost:11434/v1/chat/completions".into();
    if std::env::args_os().any(|arg| arg == "--island-polish-check") {
        let step = std::cell::Cell::new(0);
        timer.start(TimerMode::Repeated, Duration::from_millis(550), move || {
            let tick = step.get();
            step.set(tick + 1);
            match tick {
                0 => {
                    ui.invoke_set_theme_mode(1);
                    let mut app = state.borrow_mut();
                    app.prefs.island_enabled = true;
                    app.prefs.quiet_hours = false;
                    app.prefs.island_hide_fullscreen = false;
                    app.db.clear_notifications().unwrap();
                    app.reload_notifications(&ui).unwrap();
                    app.push_notification(&ui, "whatsapp", "wa:uji", "Budi", "Laporan sudah siap untuk diperiksa.", "wa-open", "", false).unwrap();
                    app.push_notification(&ui, "reminder", "alarm:99", "Pengingat", "Rapat pukul 14.00", "snooze-alarm", "99", false).unwrap();
                    app.sync_island(&ui, true);
                    island_ui.window().set_size(slint::LogicalSize::new(1280., 28.));
                }
                1 => {
                    assert_eq!(island_ui.get_clock_text().len(), 8);
                    assert!(!island_ui.get_date_text().is_empty());
                    snapshot_win(island_ui.window(), "polish-bar-1280");
                    click_window(island_ui.window(), island_ui.get_resource_hit_x(), 14.0);
                    assert_eq!(island_ui.get_mode(), 0);
                    click_window(island_ui.window(), island_ui.get_ai_button_hit_x(), 14.0);
                    assert!(island_ui.get_ai_quick_open());
                    island_ui.window().set_size(slint::LogicalSize::new(1280., 610.));
                }
                2 => {
                    snapshot_win(island_ui.window(), "polish-ai-empty");
                    island_ui.invoke_ai_new_session();
                    island_ui.invoke_ai_send("Ringkas kondisi aplikasi.".into());
                }
                3..=12 if ui.get_ai_busy() => {}
                3..=12 if island_ui.get_ai_messages().row_count() > 0 && !island_ui.get_ai_history_open() && !island_ui.get_ai_inspector_open() => {
                    snapshot_win(island_ui.window(), "polish-ai-chat");
                    island_ui.set_ai_history_open(true);
                }
                3..=12 if island_ui.get_ai_history_open() => {
                    snapshot_win(island_ui.window(), "polish-ai-history");
                    island_ui.set_ai_history_open(false);
                    island_ui.set_ai_inspector_open(true);
                }
                3..=12 if island_ui.get_ai_inspector_open() => {
                    snapshot_win(island_ui.window(), "polish-ai-context");
                    island_ui.set_ai_inspector_open(false);
                    click_window(island_ui.window(), island_ui.get_notif_pill_hit_x(), 14.0);
                    assert_eq!(island_ui.get_mode(), 3);
                    assert!(!island_ui.get_ai_quick_open());
                    island_ui.window().set_size(slint::LogicalSize::new(1280., 412.));
                    click_window(island_ui.window(), island_ui.get_notif_pill_hit_x(), 14.0);
                    assert_eq!(island_ui.get_mode(), 0);
                    click_window(island_ui.window(), island_ui.get_notif_pill_hit_x(), 14.0);
                    assert_eq!(island_ui.get_mode(), 3);
                    step.set(13);
                }
                13 => {
                    snapshot_win(island_ui.window(), "polish-notifications");
                    island_ui.invoke_set_notif_filter(1);
                }
                14 => {
                    snapshot_win(island_ui.window(), "polish-notifications-wa");
                    island_ui.set_mode(0);
                    ui.invoke_set_theme_mode(0);
                    island::set_test_monitor_width(1024);
                    state.borrow_mut().sync_island(&ui, true);
                    island_ui.window().set_size(slint::LogicalSize::new(1024., 28.));
                }
                15 => {
                    snapshot_win(island_ui.window(), "polish-bar-1024-light");
                    ui.invoke_open_ai();
                    island_ui.window().set_size(slint::LogicalSize::new(1024., 610.));
                }
                16 => {
                    snapshot_win(island_ui.window(), "polish-ai-light");
                    state.borrow_mut().close_island_chat(&ui, false);
                    island::set_test_monitor_width(1440);
                    state.borrow_mut().sync_island(&ui, true);
                    island_ui.window().set_size(slint::LogicalSize::new(1440., 28.));
                }
                17 => {
                    assert_eq!(island_ui.get_edge_w(), 1440.0);
                    snapshot_win(island_ui.window(), "polish-bar-1440");
                    island::set_test_monitor_width(1920);
                    state.borrow_mut().sync_island(&ui, true);
                    island_ui.window().set_size(slint::LogicalSize::new(1920., 28.));
                }
                18 => {
                    assert_eq!(island_ui.get_edge_w(), 1920.0);
                    snapshot_win(island_ui.window(), "polish-bar-1920");
                    island::set_test_monitor_width(1280);
                    let out = std::path::PathBuf::from(std::env::var_os("RK_SHOTS").unwrap()).join("polish-result.txt");
                    std::fs::write(out, "Island polish UI OK").unwrap();
                    slint::quit_event_loop().unwrap();
                }
                _ => panic!("Island polish check timed out"),
            }
        });
        return timer;
    }
    if std::env::args_os().any(|arg| arg == "--ai-island-check") {
        let step = std::cell::Cell::new(0);
        let phase = std::cell::Cell::new(0);
        timer.start(TimerMode::Repeated, Duration::from_millis(350), move || {
            let tick = step.get();
            step.set(tick + 1);
            match tick {
                0 => {
                    let mut app = state.borrow_mut();
                    app.prefs.island_enabled = false;
                    drop(app);
                    ui.invoke_navigate(0);
                    ui.invoke_open_ai();
                    assert_eq!(ui.get_page(), 0);
                    assert!(island_ui.get_ai_quick_open());
                    assert_eq!(island_ui.get_ai_mode(), ai::MODE_ASK);
                    snapshot_win(island_ui.window(), "island-ai-empty");
                    let left = (island_ui.get_edge_w() - island_ui.get_ai_width()) / 2.0;
                    click_window(island_ui.window(), left + island_ui.get_ai_width() - 228.0, 27.0);
                    assert!(island_ui.get_ai_history_open());
                    snapshot_win(island_ui.window(), "island-ai-history");
                    click_window(island_ui.window(), left + island_ui.get_ai_width() - 144.0, 27.0);
                    assert!(!island_ui.get_ai_history_open());
                    island_ui.invoke_ai_draft_changed("Draf sesi pertama".into());
                }
                1 => {
                    island_ui.invoke_ai_new_session();
                    let mut app = state.borrow_mut();
                    app.sync_island(&ui, true);
                    assert!(island_ui.get_ai_draft().is_empty());
                    app.close_island_chat(&ui, false);
                    assert!(!island_ui.get_ai_quick_open());
                    drop(app);
                    ui.invoke_open_ai();
                    let original = island_ui.get_ai_sessions().iter()
                        .find(|s| s.id != island_ui.get_ai_session_id()).unwrap().id;
                    island_ui.invoke_ai_select_session(original);
                    state.borrow_mut().sync_island(&ui, true);
                    assert_eq!(island_ui.get_ai_draft().as_str(), "Draf sesi pertama");
                    island_ui.invoke_ai_send("Ringkas kondisi aplikasi.".into());
                }
                2..=20 if phase.get() == 0 => {
                    if ui.get_ai_busy() { return; }
                    assert!(island_ui.get_ai_messages().iter().any(|m| !m.is_user));
                    snapshot_win(island_ui.window(), "island-ai-chat");
                    island_ui.set_ai_inspector_open(true);
                    snapshot_win(island_ui.window(), "island-ai-context");
                    island_ui.invoke_ai_settings();
                    assert_eq!(ui.get_page(), 8);
                    assert!(ui.get_ai_config_open());
                    assert!(!island_ui.get_ai_quick_open());
                    snapshot(&ui, "island-ai-settings");
                    ui.set_ai_config_open(false);
                    ui.invoke_open_ai();
                    assert!(island_ui.get_ai_messages().iter().any(|m| !m.is_user));
                    island_ui.invoke_ai_set_mode(ai::MODE_AGENT);
                    island_ui.invoke_ai_send("Hapus tugas uji.".into());
                    phase.set(1);
                }
                2..=20 if phase.get() == 1 => {
                    if !ui.get_ai_has_confirm() { return; }
                    assert_eq!(ui.get_page(), 8);
                    assert!(island_ui.get_ai_quick_open());
                    assert!(island_ui.get_ai_has_confirm());
                    snapshot_win(island_ui.window(), "island-ai-confirm");
                    island_ui.invoke_ai_approve_tool(false);
                    phase.set(2);
                }
                2..=20 => {
                    if ui.get_ai_busy() { return; }
                    assert!(!ui.get_ai_has_confirm());
                    let out = PathBuf::from(std::env::var_os("RK_SHOTS").unwrap()).join("ai-result.txt");
                    std::fs::write(out, "AI Island UI OK").unwrap();
                    slint::quit_event_loop().unwrap();
                }
                _ => panic!("AI Island check timed out"),
            }
        });
        return timer;
    }
    let whatsapp_only = std::env::args_os().any(|arg| arg == "--whatsapp-ui-check");
    let step = std::cell::Cell::new(if whatsapp_only { 79 } else { 0 });
    timer.start(TimerMode::Repeated, Duration::from_millis(410), move || {
        let i = step.get();
        step.set(i + 1);
        match i {
            0 => {
                snapshot(&ui, "empty");
                for title in [
                    "Baca ulang hasil rapat",
                    "Perbarui laporan mingguan",
                    "Susun agenda hari Senin",
                ] {
                    ui.set_quick(title.into());
                    ui.invoke_command("quick".into());
                }
                assert_eq!(ui.get_task_count(), 3);
                ui.invoke_create(TASK);
                ui.set_draft_title("Tinjau prioritas tim".into());
                ui.invoke_doc_text_edited(0, "Bandingkan target kuartal ini.".into());
                ui.set_draft_tag("Kerja".into());
                ui.invoke_task_due_preset("today".into());
                ui.invoke_command("save".into());
                ui.invoke_create(ALARM);
                ui.set_draft_title("Kirim ringkasan rapat".into());
                ui.invoke_reminder_preset("30".into());
                ui.set_draft_repeat(1);
                ui.invoke_command("save".into());
                ui.invoke_create(NOTE);
                ui.set_draft_title("Ide untuk minggu depan".into());
                ui.set_draft_tag("Ide".into());
                ui.invoke_doc_text_edited(0, "Agenda".into());
                ui.invoke_doc_toggle_fmt("b".into());
                ui.invoke_doc_add_block(4);
                ui.invoke_doc_text_edited(1, "Siapkan daftar pertanyaan".into());
                ui.invoke_doc_add_block(4);
                ui.invoke_doc_text_edited(2, "Tinjau draf anggaran".into());
                ui.invoke_doc_toggle_check(2);
                ui.invoke_command("save".into());
                ui.set_toast("".into());
                ui.set_toast_action_label("".into());
            }
            1 => {
                snapshot(&ui, "home");
                click(&ui, 90., 117.);
                assert_eq!(ui.get_page(), 1);
                assert_eq!(ui.get_items().row_count(), 6);
                let row = ui.get_items().row_data(0).unwrap();
                assert!(row.checkable);
                click(&ui, 225., 208.);
                assert_eq!(ui.get_completed(), 1);
            }
            2 => {
                snapshot(&ui, "tasks");
                ui.set_toast("".into());
                ui.set_toast_action_label("".into());
                ui.invoke_navigate(0);
                ui.invoke_command("focus-add15".into());
                ui.invoke_command("play".into());
                assert!(ui.get_running());
                ui.set_popup(5);
            }
            3 => {
                snapshot(&ui, "focus");
                ui.set_popup(0);
                ui.invoke_command("play".into());
                ui.invoke_navigate(1);
            }
            4 => {
                // Find the rich note item inside the unified Agenda list and open its Word-like editor.
                let items = ui.get_items();
                let note_row = (0..items.row_count())
                    .map(|idx| items.row_data(idx).unwrap())
                    .find(|r| r.title == "Ide untuk minggu depan")
                    .unwrap();
                ui.invoke_action("edit".into(), note_row);
                assert!(ui.get_rich_note_open());
                ui.invoke_doc_add_block(4);
                ui.invoke_doc_text_edited(1, "Cek lampiran laporan PDF".into());
                ui.invoke_doc_toggle_fmt("b".into());
                assert_eq!(ui.get_note_check_total(), 3);
                snapshot(&ui, "composer-edit");
                ui.invoke_command("discard-note".into());
            }
            5 => {
                snapshot(&ui, "notes");
                ui.invoke_create(4);
                ui.set_draft_title("Evaluasi mingguan".into());
                ui.invoke_doc_text_edited(0, "Cek progres proyek dan kirim ringkasan.".into());
                ui.invoke_draft_edited();
                ui.set_draft_repeat(2);
            }
            6 => {
                snapshot(&ui, "alarm");
                ui.invoke_command("discard-note".into());
                ui.set_popup(0);
                ui.invoke_navigate(5);
                ui.invoke_create(5);
                ui.set_draft_title("VS Code".into());
                ui.set_draft_body("https://example.com".into());
                ui.set_draft_tag("Kerja".into());
                ui.set_draft_launch_monitor(1);
                ui.set_draft_launch_zone(3);
                ui.set_draft_star(true);
                ui.invoke_command("save".into());
                ui.invoke_create(5);
                ui.set_draft_title("Chrome Kerja".into());
                let chrome_target = native::find_chrome_exe().unwrap_or_else(|| "https://example.com".into());
                ui.set_draft_body(chrome_target.into());
                ui.set_draft_tag("Kerja".into());
                ui.set_draft_launch_monitor(2);
                ui.set_draft_launch_zone(2);
                ui.set_draft_launch_profile("Profile 1".into());
                ui.invoke_command("save".into());
                ui.invoke_create(5);
                ui.set_draft_title("Spotify".into());
                ui.set_draft_body("https://example.com".into());
                ui.set_draft_tag("Santai".into());
                ui.set_draft_launch_monitor(1);
                ui.set_draft_launch_zone(5);
                ui.invoke_command("save".into());
                ui.invoke_open_app_picker(0);
            }
            7 => {
                snapshot(&ui, "launcher");
                ui.set_popup(0);
                ui.invoke_navigate(8);
                ui.set_toast("".into());
                ui.set_update_available(true);
                ui.set_update_busy(true);
                ui.set_update_installing(true);
                ui.set_update_progress(0.62);
                ui.set_update_status("Mengunduh: 19.8 / 32.0 MB (62%)".into());
            }
            8 => {
                snapshot(&ui, "settings");
                ui.set_update_available(false);
                ui.set_update_busy(false);
                ui.set_update_installing(false);
                ui.set_update_progress(0.0);
                ui.set_update_status(format!("Versi terpasang: v{}", updater::APP_VERSION).into());
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
                ui.invoke_navigate(0);
            }
            9 => {
                snapshot(&ui, "small");
                ui.invoke_navigate(8);
            }
            10 => {
                snapshot(&ui, "small-settings");
                let has_tray = state.borrow().native.tray_ok;
                if has_tray {
                    ui.window()
                        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
                    assert!(!ui.window().is_visible());
                    assert!(native::Native::new().unwrap().is_none());
                }
            }
            11 => {}
            12 => {
                assert!(ui.window().is_visible());
                ui.invoke_navigate(1);
                ui.set_query("prioritas".into());
                ui.invoke_refresh();
                assert_eq!(ui.get_items().row_count(), 1);
                ui.invoke_action("remove".into(), ui.get_items().row_data(0).unwrap());
                ui.invoke_command("confirm".into());
                assert_eq!(ui.get_items().row_count(), 0);
                // Exercise Undo restore!
                ui.invoke_toast_action();
                assert_eq!(ui.get_items().row_count(), 1);
                ui.set_toast("".into());
                ui.set_toast_action_label("".into());
                ui.invoke_navigate(9);
            }
            15 => {
                snapshot(&ui, "zones-small");
                ui.invoke_windows_change("layout".into(), 4);
                assert_eq!(ui.get_active_layout(), 4);
                ui.invoke_windows_change("shift".into(), 0);
                assert!(ui.get_use_shift());
                ui.invoke_windows_change("gap".into(), 14);
                assert_eq!(ui.get_layout_gap(), 14);
                ui.window().set_size(slint::LogicalSize::new(1110., 742.));
            }
            16 => {
                snapshot(&ui, "zones-grid");
                ui.invoke_windows_change("layout".into(), 3);
                ui.invoke_windows_change("shift".into(), 1);
                ui.invoke_windows_change("gap".into(), 0);
                ui.set_toast("".into());
            }
            17 => {
                ui.invoke_windows_save_preset("Fokus".into());
                ui.set_toast("".into());
                snapshot(&ui, "zones");
                ui.invoke_navigate(10);
            }
            18 => {
                snapshot(&ui, "audio");
                assert!(!ui.get_audio_on());
                assert!(ui.get_audio_outputs().row_count() >= 2);
                let first_id = ui.get_audio_outputs().row_data(1).unwrap().id;
                ui.invoke_audio_output_toggle(first_id.clone());
                ui.invoke_audio_output_volume(first_id.clone(), 72);
                ui.invoke_audio_output_delay(first_id.clone(), 80);
                ui.invoke_audio_output_mute(first_id.clone());
                ui.invoke_audio_save_preset("Malam".into());
                ui.invoke_audio_toggle();
                ui.invoke_set_theme_mode(1); // Switch to Dark theme to verify full dark rendering!
                ui.set_toast("".into());
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
            }
            19 => {
                snapshot(&ui, "audio-small");
                ui.window().set_size(slint::LogicalSize::new(1110., 742.));
                ui.invoke_navigate(0);
            }
            20 => {
                snapshot(&ui, "home-dark");
                ui.invoke_create(NOTE);
                ui.set_draft_title("Persiapan rapat Senin".into());
                ui.invoke_doc_text_edited(0, "Ringkasan pembukaan".into());
                ui.invoke_doc_add_block(4);
                ui.invoke_doc_text_edited(1, "Tinjau progres mingguan".into());
                ui.invoke_doc_add_block(4);
                ui.set_draft_dirty(false);
            }
            21 => {
                snapshot(&ui, "composer-dark");
                ui.invoke_command("discard-note".into());
                ui.set_popup(0);
                ui.set_ws_tab(0);
                ui.invoke_navigate(5);
                let ws_id = ui.get_ws_active_id();
                ui.invoke_ws_set_layout(4);
                ui.invoke_ws_assign_slot(0, "Google Chrome".into(), "https://example.com".into(), "".into());
                {
                    let a = state.borrow();
                    let _ = a.db.set_workspace_slot(
                        ws_id,
                        1,
                        0,
                        "Google Chrome",
                        &native::find_chrome_exe().unwrap_or_else(|| "https://example.com".into()),
                        "Profile 11",
                    );
                    let _ = a.db.set_workspace_slot(ws_id, 1, 1, "VS Code", "https://example.com", "");
                    let _ = a.db.set_workspace_slot(ws_id, 1, 2, "Terminal", "https://example.com", "");
                }
                ui.invoke_ws_select(ws_id);
                ui.set_toast("".into());
            }
            22 => {
                snapshot(&ui, "workspace-canvas");
                ui.invoke_ws_set_layout(3);
                ui.invoke_ws_set_split(62);
            }
            23 => {
                snapshot(&ui, "workspace-splitter");
                ui.invoke_ws_open_slot_editor(0);
                ui.set_ws_slot_is_chrome(true);
                ui.set_chrome_profile_names(model(vec![
                    "Otomatis (profil terakhir)".into(),
                    "Personal (Default)".into(),
                    "Student Account (Profile 1)".into(),
                    "にき (Profile 11)".into(),
                ]));
                ui.set_ws_chrome_profile_index(3);
                ui.set_ws_slot_profile("Profile 11".into());
            }
            24 => {
                snapshot(&ui, "workspace-slot-edit");
                ui.set_ws_slot_modal(false);
                ui.set_ws_tab(1);
                ui.invoke_refresh();
            }
            25 => {
                snapshot(&ui, "launcher-page");
                ui.set_ws_tab(2);
                ui.invoke_navigate(8);
                state.borrow_mut().prefs.island_show_media = false;
                island_ui.set_mode(0);
                island_ui.set_alert_active(false);
                state.borrow_mut().sync_island(&ui, true);
            }
            26 => {
                snapshot_win(island_ui.window(), "island-hairline");
                island_ui.set_mode(1);
                island_ui.set_alert_active(false);
                state.borrow_mut().sync_island(&ui, true);
            }
            27 => {
                snapshot_win(island_ui.window(), "island-hover");
                state.borrow_mut().prefs.island_show_media = true;
                island_ui.set_mode(1);
                island_ui.set_alert_active(true);
                island_ui.set_alert_kind(1);
                island_ui.set_alert_text("Kirim ringkasan rapat".into());
            }
            28 => {
                snapshot_win(island_ui.window(), "island-peek");
                island_ui.set_alert_active(false);
                island_ui.set_mode(2);
                let mut a = state.borrow_mut();
                a.keylogger.push_sample(&[b'S' as u16, b'O' as u16, b'R' as u16, b'E' as u16, b'L' as u16, b'A' as u16]);
                a.sync_island(&ui, true);
            }
            29 => {
                snapshot_win(island_ui.window(), "island-now-media");
                state.borrow_mut().focus.toggle(Instant::now());
                state.borrow_mut().sync_island(&ui, true);
            }
            30 => {
                snapshot_win(island_ui.window(), "island-now-both");
                island_ui.set_workspaces(model(vec![
                    IslandWorkspace { id: 1, name: "Kerja".into() },
                    IslandWorkspace { id: 2, name: "Belajar".into() },
                    IslandWorkspace { id: 3, name: "Santai".into() },
                ]));
                state.borrow_mut().prefs.island_bar_mode = 1;
                island_ui.set_mode(0);
                island_ui.set_alert_active(false);
                state.borrow_mut().sync_island(&ui, true);
            }
            31 => {
                snapshot_win(island_ui.window(), "island-fullbar");
                state.borrow_mut().prefs.island_bar_mode = 1;
                state.borrow_mut().prefs.island_show_media = false;
                island_ui.set_mode(2);
                state.borrow_mut().sync_island(&ui, true);
            }
            32 => {
                snapshot_win(island_ui.window(), "island-now-focus");
                state.borrow_mut().prefs.island_show_media = true;
                state.borrow_mut().focus.toggle(Instant::now());
                ui.set_popup(4);
            }
            33 => {
                snapshot(&ui, "autostart-dark");
                ui.invoke_autostart_answer(false);
                ui.invoke_set_theme_mode(0);
                // Populate sample Disk Analyzer scan to visually verify WizTree-style UI.
                {
                    let mut a = state.borrow_mut();
                    a.refresh_disk_drives(&ui);
                    let mut arena = disk::ScanArena::new("C:\\");
                    let gb = 1024u64 * 1024 * 1024;
                    let ts = 1_798_400_000i64;
                    let users = arena.push_node(Some(0), "Users", 0, ts, true);
                    let pf = arena.push_node(Some(0), "Program Files", 0, ts, true);
                    let win = arena.push_node(Some(0), "Windows", 0, ts, true);
                    let _ = arena.push_node(Some(0), "pagefile.sys", 16 * gb, ts, false);
                    let kuron = arena.push_node(Some(users), "kuron", 0, ts, true);
                    let videos = arena.push_node(Some(kuron), "Videos", 0, ts, true);
                    let _ = arena.push_node(Some(kuron), "Arsip_Kerja_2026.zip", 24 * gb, ts, false);
                    let _ = arena.push_node(Some(kuron), "Dokumentasi.pdf", 18 * gb, ts, false);
                    let _ = arena.push_node(Some(kuron), "cache_bundle.db", 12 * gb, ts, false);
                    let wsl = arena.push_node(Some(kuron), "wsl", 0, ts, true);
                    let _ = arena.push_node(Some(wsl), "ext4.vhdx", 44 * gb, ts, false);
                    let _ = arena.push_node(Some(videos), "Proyek_Film_4K.mp4", 36 * gb, ts, false);
                    let _ = arena.push_node(Some(win), "Proyek_Film_4K.mp4", 36 * gb, ts, false);
                    let _ = arena.push_node(Some(videos), "B_Roll_RAW.mkv", 18 * gb, ts, false);
                    let _ = arena.push_node(Some(pf), "Editor_Suite.exe", 34 * gb, ts, false);
                    let _ = arena.push_node(Some(pf), "Aset_Foto.psd", 20 * gb, ts, false);
                    let _ = arena.push_node(Some(pf), "Foto_Liburan.jpg", 12 * gb, ts, false);
                    let _ = arena.push_node(Some(win), "kernel_bundle.dll", 24 * gb, ts, false);
                    let _ = arena.push_node(Some(win), "WinSxS_pkg.cab", 14 * gb, ts, false);
                    let res = disk::finalize_scan("C:\\".into(), arena, 1420, false);
                    a.disk_zoom_idx = 0;
                    {
                        let mut st = a.disk_models.borrow_mut();
                        st.expanded.clear();
                        st.expanded.insert(users);
                        st.expanded.insert(kuron);
                        st.scan = Some(res);
                    }
                    a.sync_disk_views(&ui);
                    ui.set_disk_selected_path("C:\\Users\\kuron\\Videos\\Proyek_Film_4K.mp4".into());
                    ui.set_disk_selected_size("36.0 GB".into());
                    ui.set_disk_selected_alloc("36.0 GB".into());
                    ui.set_disk_selected_color(slint::Color::from_rgb_u8(177, 12, 11));
                    ui.set_disk_selected_is_dir(false);
                    ui.set_disk_selected_ext(".mp4".into());
                }
                ui.invoke_set_theme_mode(1);
                ui.set_disk_tab(0);
                ui.invoke_navigate(11);
            }
            34 => {
                snapshot(&ui, "disk-split");
                ui.invoke_disk_set_dup_method(1);
                ui.set_disk_tab(1);
            }
            35 => {
                snapshot(&ui, "disk-files-dup");
                ui.invoke_disk_set_dup_method(0);
                ui.set_disk_tab(0);
                ui.set_disk_modal_mode(1);
            }
            36 => {
                snapshot(&ui, "disk-export-modal");
                ui.set_disk_modal_mode(0);
                ui.invoke_set_theme_mode(0);
                // Snapshot smart contextual slot states via real sync_island resolution.
                {
                    let mut a = state.borrow_mut();
                    a.prefs.island_bar_mode = 1;
                    a.prefs.island_show_media = false;
                    island_ui.set_mode(0);
                    island_ui.set_alert_active(false);
                    island_ui.set_workspaces(model(vec![
                        IslandWorkspace { id: 1, name: "Kerja".into() },
                        IslandWorkspace { id: 2, name: "Belajar".into() },
                        IslandWorkspace { id: 3, name: "Santai".into() },
                    ]));
                    a.island_pulse_step = 0;
                    a.sync_island(&ui, true);
                }
            }
            37 => {
                snapshot_win(island_ui.window(), "island-ctx-reminder");
                {
                    let mut a = state.borrow_mut();
                    if let Ok(entries) = a.db.agenda_entries() {
                        for e in entries {
                            if e.remind || e.kind == ALARM {
                                let _ = a.db.remove(e.id);
                            }
                        }
                    }
                    a.island_pulse_step = 0;
                    a.sync_island(&ui, false);
                }
            }
            38 => {
                snapshot_win(island_ui.window(), "island-ctx-audio");
                {
                    let mut a = state.borrow_mut();
                    a.prefs.audio.enabled = false;
                    a.prefs.ambient_mode = 0;
                    a.island_pulse_step = 0;
                    a.sync_island(&ui, false);
                }
            }
            39 => {
                snapshot_win(island_ui.window(), "island-ctx-date");
                {
                    let mut a = state.borrow_mut();
                    a.prefs.audio.enabled = true;
                    a.keylogger.push_sample_in_app(
                        &[b'H' as u16, b'A' as u16, b'L' as u16, b'O' as u16, 0x20, b'S' as u16, b'O' as u16, b'R' as u16, b'E' as u16, b'L' as u16, b'A' as u16],
                        "Notepad",
                        "Catatan_Kerja.txt",
                    );
                }
                ui.set_keylog_tab(0);
                ui.invoke_navigate(12);
            }
            40 => {
                snapshot(&ui, "keylog-sessions");
                ui.set_keylog_tab(1);
            }
            41 => {
                snapshot(&ui, "keylog-raw");
                ui.invoke_keylog_clear();
            }
            42 => {
                snapshot(&ui, "keylog-confirm");
                ui.set_popup(0);
                ui.invoke_navigate(13);
            }
            43 => {
                // Verify empty state renders full-width with zero right-side void on wide screens!
                ui.window().set_size(slint::LogicalSize::new(1440.0, 860.0));
                ui.set_toast("".into());
            }
            44 => {
                snapshot_win(island_ui.window(), "ai-island-empty");
                ui.invoke_navigate(8);
                ui.set_ai_config_open(true);
            }
            45 => {
                snapshot(&ui, "ai-config");
                ui.set_ai_config_open(false);
                ui.invoke_ai_send("Halo Sorela, ringkas kondisi aplikasi".into());
            }
            46 => {
                let _ = state.borrow_mut().poll_ai(&ui);
                let _ = state.borrow_mut().poll_ai(&ui);
                island_ui.set_ai_inspector_open(true);
            }
            47 => {
                let _ = state.borrow_mut().poll_ai(&ui);
                if let Some(m) = ui.get_ai_messages().iter().last() {
                    ui.invoke_ai_toggle_trace(m.id);
                }
                snapshot_win(island_ui.window(), "ai-chat-inspector");
                ui.set_ai_draft("/".into());
                ui.invoke_ai_draft_changed("/".into());
            }
            48 => {
                island_ui.set_ai_inspector_open(false);
                snapshot_win(island_ui.window(), "ai-slash");
                ui.invoke_ai_run_slash("/compact".into());
                let _ = state.borrow_mut().poll_ai(&ui);
                ui.invoke_navigate(0);
                ui.invoke_set_theme_mode(1);
                ui.set_toast("".into());
                state.borrow_mut().sync_island(&ui, true);
            }
            49 => {
                snapshot(&ui, "v21-home-dark");
                ui.invoke_toggle_sidebar();
            }
            50 => {
                snapshot(&ui, "v21-home-collapsed");
                ui.invoke_toggle_sidebar();
                ui.invoke_set_theme_mode(0);
            }
            51 => {
                snapshot(&ui, "v21-home-light");
                ui.invoke_set_theme_mode(1);
                ui.invoke_navigate(8);
            }
            52 => {
                snapshot(&ui, "v21-settings-dark");
                {
                    let a = state.borrow();
                    let sid2 = a.db.create_ai_session("halo").unwrap();
                    let _ = a.db.append_ai_message_ex(
                        sid2,
                        "assistant",
                        "Fokus: 1j 18m dari target 8j, masih berjalan.\nTugas aktif: Tes Buta Warna, Tes DISC, Tes IST.\nPC: CPU 34%, RAM 72%, GPU 11%, disk 0%; WiFi 0 Mbps.\nCatatan: Baris panjang keempat tidak boleh menimpa sesi berikutnya.",
                        "",
                        "",
                        0,
                        0,
                        0,
                        "Hermes",
                        0,
                    );
                }
                ui.invoke_navigate(13);
                island_ui.set_ai_inspector_open(true);
                island_ui.set_alert_active(false);
                island_ui.set_mode(2);
                island_ui.set_ai_quick_open(true);
                state.borrow_mut().sync_island(&ui, true);
            }
            53 => {
                snapshot_win(island_ui.window(), "v21-ai-dark");
                snapshot_win(island_ui.window(), "v211-island-ai-scroll");
                island_ui.set_ai_quick_open(false);
                island_ui.set_mode(1);
                island_ui.set_alert_active(true);
                island_ui.set_alert_kind(3);
                island_ui.set_alert_text("Sematan jendela dilepas".into());
                island_ui.set_alert_progress(0.68);
                state.borrow_mut().sync_island(&ui, true);
            }
            54 => {
                snapshot_win(island_ui.window(), "v21-hud-pin");
                island_ui.set_alert_kind(1);
                island_ui.set_alert_text("Kirim ringkasan rapat tim".into());
                island_ui.set_alert_progress(0.45);
                state.borrow_mut().sync_island(&ui, true);
                ui.invoke_navigate(11);
                ui.set_disk_modal_mode(4);
            }
            55 => {
                snapshot_win(island_ui.window(), "v21-hud-reminder");
                snapshot(&ui, "disk-perm-modal");
                ui.set_disk_modal_mode(0);
                ui.invoke_navigate(14);
            }
            56 => {
                snapshot(&ui, "tools-hub");
                ui.invoke_navigate(15);
            }
            57 => {
                snapshot(&ui, "about-donate");
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
                ui.invoke_navigate(0);
            }
            58 => {
                snapshot(&ui, "resp-940-home");
                island_ui.set_ai_inspector_open(true);
                ui.invoke_navigate(13);
            }
            59 => {
                snapshot_win(island_ui.window(), "resp-940-ai-overlay");
                island_ui.set_ai_inspector_open(false);
                ui.set_ws_tab(0);
                ui.invoke_navigate(5);
            }
            60 => {
                snapshot(&ui, "resp-940-workspace");
                ui.invoke_disk_set_option("classic".into(), 1);
                ui.set_disk_tab(0);
                ui.invoke_navigate(11);
            }
            61 => {
                snapshot(&ui, "resp-940-disk-classic-dark");
                ui.set_disk_tab(1);
            }
            62 => {
                snapshot(&ui, "resp-940-disk-files-classic");
                ui.invoke_disk_set_option("classic".into(), 0);
                ui.invoke_navigate(8);
            }
            63 => {
                snapshot(&ui, "resp-940-settings");
                ui.invoke_navigate(14);
            }
            64 => {
                snapshot(&ui, "resp-940-tools");
                ui.invoke_navigate(15);
            }
            65 => {
                snapshot(&ui, "resp-940-about");
                ui.window().set_size(slint::LogicalSize::new(1280., 720.));
                ui.invoke_set_theme_mode(0);
                ui.invoke_navigate(14);
            }
            66 => {
                snapshot(&ui, "resp-1280-tools-light");
                ui.invoke_navigate(15);
            }
            67 => {
                snapshot(&ui, "resp-1280-about-light");
                ui.invoke_navigate(8);
            }
            68 => {
                snapshot(&ui, "resp-1280-settings-light");
                island_ui.set_ai_inspector_open(true);
                ui.invoke_navigate(13);
            }
            69 => {
                snapshot_win(island_ui.window(), "resp-1280-ai-light");
                ui.invoke_set_theme_mode(1);
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
                ui.invoke_open_agenda(3);
            }
            70 => {
                // Vault unconfigured gate (dark 940x644)
                snapshot(&ui, "v29-vault-setup-gate-dark");
                ui.invoke_open_vault_modal(1);
                ui.set_vault_pw("rahasia123".into());
                ui.set_vault_pw_confirm("rahasia123".into());
            }
            71 => {
                snapshot(&ui, "v29-vault-password-modal");
                ui.invoke_submit_vault_modal();
                assert!(ui.get_vault_configured() && ui.get_vault_unlocked());
                // Create a vaulted rich note & verify it is encrypted in SQLite
                ui.invoke_create(NOTE);
                ui.set_draft_title("Catatan Rahasia CEO".into());
                ui.invoke_doc_text_edited(0, "Isi sangat rahasia untuk pengujian Vault.".into());
                ui.invoke_doc_toggle_fmt("b".into());
                ui.invoke_doc_toggle_fmt("i".into());
                ui.invoke_doc_toggle_fmt("u".into());
                ui.invoke_doc_set_align(1);
                ui.invoke_doc_add_block(4);
                ui.invoke_doc_text_edited(1, "Verifikasi enkripsi AES-256-GCM".into());
                assert!(ui.get_draft_vaulted());
                snapshot(&ui, "v29-rich-note-vault-dark");
                ui.invoke_command("save".into());
                assert_eq!(ui.get_vault_count(), 1);
                assert_eq!(ui.get_items().row_count(), 1);
                // Confirm raw SQLite row is encrypted ciphertext (SV1:), NOT plaintext!
                {
                    let a = state.borrow();
                    let raw = a
                        .db
                        .agenda_entries()
                        .unwrap()
                        .into_iter()
                        .find(|e| e.vaulted)
                        .unwrap();
                    assert!(raw.title.starts_with("SV1:"));
                    assert!(raw.body.starts_with("SV1:"));
                    assert!(raw.doc_json.starts_with("SV1:"));
                }
                ui.invoke_lock_vault();
                assert!(!ui.get_vault_unlocked());
                assert_eq!(ui.get_items().row_count(), 0);
            }
            72 => {
                // Vault locked gate & switch to Light 1280x720 for Rich Note check
                snapshot(&ui, "v29-vault-locked-dark");
                ui.window().set_size(slint::LogicalSize::new(1280., 720.));
                ui.invoke_set_theme_mode(0);
                ui.invoke_create(NOTE);
                ui.set_draft_title("Rencana Proyek Q1".into());
                ui.invoke_doc_text_edited(0, "Ringkasan Eksekutif".into());
                ui.invoke_doc_cycle_font();
                ui.invoke_doc_step_size(2);
                ui.invoke_doc_toggle_fmt("b".into());
                ui.invoke_doc_add_block(3);
                ui.invoke_doc_text_edited(1, "Poin utama presentasi dan dokumen PDF".into());
            }
            73 => {
                snapshot(&ui, "v29-rich-note-light");
                ui.invoke_command("discard-note".into());
                // v0.34.0 Alat Desktop, AI privacy, Keylog, Disk, About & Home check (without Jaringan)
                ui.invoke_navigate(14);
            }
            74 => {
                snapshot(&ui, "v34-tools-hub-light");
                ui.invoke_navigate(13);
            }
            75 => {
                snapshot_win(island_ui.window(), "v34-ai-privacy-dark-940");
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
                ui.invoke_set_theme_mode(1);
                ui.invoke_navigate(12);
                ui.set_keylog_tab(1);
            }
            76 => {
                snapshot(&ui, "v34-keylog-raw-dark-940");
                ui.invoke_navigate(11);
                ui.set_disk_tab(1);
                ui.set_disk_selected_path("C:\\Users\\kuron\\Documents\\Proyek_Film_Dokumenter_Final_Cut_4K\\video_master.mkv".into());
                ui.set_disk_selected_size("14.2 GB".into());
                ui.set_disk_selected_alloc("14.2 GB".into());
            }
            77 => {
                snapshot(&ui, "v34-disk-files-dock-940");
                ui.invoke_set_theme_mode(0);
                ui.invoke_navigate(15);
            }
            78 => {
                snapshot(&ui, "v34-about-light-940");
                ui.invoke_set_theme_mode(1);
                ui.window().set_size(slint::LogicalSize::new(1600., 900.));
                ui.invoke_navigate(0);
            }
            79 => {
                snapshot(&ui, "v34-home-dark-1600");
                ui.invoke_set_theme_mode(1);
                ui.window().set_size(slint::LogicalSize::new(1280., 720.));
                state.borrow_mut().whatsapp.set_simulated_unread(3);
                ui.set_wa_unread(3);
                island_ui.set_wa_unread(3);
                ui.invoke_navigate(16);
            }
            80 => {
                assert_eq!(ui.get_page(), 16);
                assert!((ui.get_wa_top() - 74.0).abs() < 1.0, "wa-top={}", ui.get_wa_top());
                assert!(ui.get_wa_width() > 900.0 && ui.get_wa_height() > 550.0);
                snapshot(&ui, "whatsapp-page-native-dark");
                ui.set_wa_menu_open(true);
            }
            81 => {
                assert!((ui.get_wa_top() - 108.0).abs() < 1.0, "wa-top-menu={}", ui.get_wa_top());
                snapshot(&ui, "whatsapp-page-menu-dark");
                ui.set_wa_menu_open(false);
                ui.set_wa_permission_pending(true);
            }
            82 => {
                snapshot(&ui, "whatsapp-page-permission-dark");
                ui.set_wa_permission_pending(false);
                ui.invoke_set_theme_mode(0);
            }
            83 => {
                snapshot(&ui, "whatsapp-page-native-light");
                ui.invoke_set_theme_mode(1);
                ui.invoke_command("wa-preview-private".into());
                ui.invoke_command("wa-memory-sleep".into());
                assert_eq!(ui.get_wa_memory(), 1);
                ui.invoke_command("wa-memory-full".into());
                assert_eq!(ui.get_wa_memory(), 2);
                ui.invoke_command("wa-memory-hemat".into());
                assert_eq!(ui.get_wa_memory(), 0);
                ui.invoke_command("wa-toggle-focus-mute".into());
                assert!(!ui.get_wa_focus_mute());
                ui.invoke_command("wa-toggle-focus-mute".into());
                assert!(ui.get_wa_focus_mute());
                ui.invoke_navigate(8);
            }
            84 => {
                assert_eq!(ui.get_wa_preview(), 2);
                snapshot(&ui, "whatsapp-settings-native");
                island_ui.window().set_size(slint::LogicalSize::new(1280., 28.));
                let mut app = state.borrow_mut();
                app.prefs.island_enabled = true;
                app.prefs.quiet_hours = false;
                app.prefs.island_hide_fullscreen = false;
                let _ = app.db.clear_notifications();
                app.reload_notifications(&ui).unwrap();
                island_ui.set_mode(0);
                app.whatsapp.set_simulated_unread(4);
                app.whatsapp.queue.push(whatsapp_queue::Card {
                    id: 1,
                    title: "Budi".into(),
                    body: "Halo, file revisi sudah saya kirim.".into(),
                    received: Instant::now(),
                    received_label: "12:20:01".into(),
                });
                app.sync_whatsapp(&ui).unwrap();
            }
            85 => {
                // Verify privacy mode stores sanitized text and permanent date + seconds clock render during media playback.
                assert_eq!(island_ui.get_alert_kind(), 4);
                assert_eq!(island_ui.get_alert_text().as_str(), "WhatsApp");
                assert_eq!(island_ui.get_clock_text().len(), 8); // HH:MM:SS
                assert!(!island_ui.get_date_text().is_empty());
                assert!(island_ui.get_media_has_session());
                snapshot_win(island_ui.window(), "whatsapp-island-private");
                ui.invoke_command("wa-preview-full".into());
                {
                    let mut a = state.borrow_mut();
                    let _ = a.db.clear_notifications();
                    a.whatsapp.queue.push(whatsapp_queue::Card {
                        id: 2,
                        title: "Budi".into(),
                        body: "Halo! Ini pesan pertama dari Budi.".into(),
                        received: Instant::now(),
                        received_label: "12:20:05".into(),
                    });
                    a.whatsapp.queue.push(whatsapp_queue::Card {
                        id: 3,
                        title: "Budi".into(),
                        body: "Tolong cek revisi laporan sebelum jam 15:00 ya, terima kasih.".into(),
                        received: Instant::now(),
                        received_label: "12:20:19".into(),
                    });
                    a.sync_whatsapp(&ui).unwrap();
                    let _ = a.push_notification(
                        &ui,
                        "reminder",
                        "alarm:77",
                        "Pengingat",
                        "14:00 Kirim laporan revisi",
                        "snooze-alarm",
                        "77",
                        false,
                    );
                    let _ = a.push_notification(
                        &ui,
                        "window",
                        "window:notice",
                        "Jendela",
                        "Sematan jendela aktif",
                        "open-page",
                        "9",
                        true,
                    );
                    a.keylogger.push_sample(&[
                        b'H' as u16, b'A' as u16, b'L' as u16, b'O' as u16, 0x20, b'S' as u16, b'O' as u16,
                    ]);
                    a.sync_island(&ui, true);
                }
            }
            86 => {
                // Latest 2 threads sit inline: Window notice (slot 0), Reminder (slot 1); WA Budi stays in history!
                assert_eq!(island_ui.get_alert_source().as_str(), "window");
                assert_eq!(island_ui.get_alert2_source().as_str(), "reminder");
                assert_eq!(island_ui.get_notif_total_count(), 4);
                assert_eq!(island_ui.get_clock_text().len(), 8);
                assert!(!island_ui.get_date_text().is_empty());
                snapshot_win(island_ui.window(), "whatsapp-island-full");
                // Add one newer WA message so Budi jumps back to slot 0 with (3) bubbles!
                {
                    let mut a = state.borrow_mut();
                    a.whatsapp.queue.push(whatsapp_queue::Card {
                        id: 4,
                        title: "Budi".into(),
                        body: "Update terakhir: lampiran PDF juga sudah siap.".into(),
                        received: Instant::now(),
                        received_label: "12:20:42".into(),
                    });
                    a.sync_whatsapp(&ui).unwrap();
                    assert!(a.open_wa_hover_slot(0));
                    a.sync_island(&ui, true);
                }
                let h = 28.0 + island_ui.get_wa_hover_h();
                island_ui.window().set_size(slint::LogicalSize::new(1280., h));
            }
            87 => {
                assert!(island_ui.get_wa_hover_open());
                assert_eq!(island_ui.get_wa_hover_waiting(), 3);
                snapshot_win(island_ui.window(), "whatsapp-island-hover-card");
                {
                    let mut a = state.borrow_mut();
                    assert!(a.open_wa_hover_slot(1));
                    a.sync_island(&ui, true);
                }
                let h = 28.0 + island_ui.get_wa_hover_h();
                island_ui.window().set_size(slint::LogicalSize::new(1280., h));
            }
            88 => {
                assert!(island_ui.get_wa_hover_open());
                assert_eq!(island_ui.get_wa_hover_slot(), 1);
                snapshot_win(island_ui.window(), "whatsapp-island-hover-card-slot2");
                // Open Mode 3 Notification Center drawer with Budi's thread expanded!
                {
                    let mut a = state.borrow_mut();
                    a.notif_expanded.insert("whatsapp|wa:budi".into());
                    a.close_wa_hover_state();
                }
                island_ui.set_mode(3);
                state.borrow_mut().sync_notif_ui();
                state.borrow_mut().sync_island(&ui, true);
                island_ui.window().set_size(slint::LogicalSize::new(1280., 28. + 384.));
            }
            89 => {
                assert_eq!(island_ui.get_mode(), 3);
                // 3 unified group cards (Budi with 3 messages inside 1 card, Window, Reminder)
                assert_eq!(island_ui.get_notif_items().row_count(), 3);
                snapshot_win(island_ui.window(), "island-notif-center-drawer");
                // Filter WhatsApp only -> 1 unified Budi card containing 3 messages
                island_ui.invoke_set_notif_filter(1);
                assert_eq!(island_ui.get_notif_items().row_count(), 1);
                // Collapsed preview snapshot (showing last messages + Lihat semua)
                state.borrow_mut().notif_expanded.clear();
                state.borrow_mut().sync_notif_ui();
                snapshot_win(island_ui.window(), "island-notif-center-collapsed");
                // Clear slot 0 via real X button and verify count drops cleanly
                island_ui.set_mode(0);
                island_ui.window().set_size(slint::LogicalSize::new(1280., 28.));
                state.borrow_mut().sync_notif_ui();
                state.borrow_mut().sync_island(&ui, true);
                let close1_x = island_ui.get_alert_close_x();
                click_window(island_ui.window(), close1_x, 14.0);
            }
            90 => {
                // Deleting Budi's thread leaves Window & Reminder promoted cleanly to the 2 slots!
                assert_eq!(island_ui.get_alert_source().as_str(), "window");
                assert_eq!(island_ui.get_alert2_source().as_str(), "reminder");
                assert_eq!(island_ui.get_notif_total_count(), 2);
                snapshot_win(island_ui.window(), "island-alert-inline-reminder");
                island_ui.invoke_notif_cmd("clear-all".into());
                assert_eq!(island_ui.get_notif_total_count(), 0);
                // Verify polished empty state on Pengingat tab with unified date+year+time button
                island_ui.invoke_set_notif_filter(2);
                island_ui.set_mode(3);
                island_ui.window().set_size(slint::LogicalSize::new(1280., 28. + 384.));
                state.borrow_mut().sync_notif_ui();
                state.borrow_mut().sync_island(&ui, true);
            }
            91 => {
                assert_eq!(island_ui.get_notif_items().row_count(), 0);
                snapshot_win(island_ui.window(), "island-notif-center-empty");
                island_ui.set_mode(0);
                island_ui.window().set_size(slint::LogicalSize::new(1280., 28.));
                state.borrow_mut().whatsapp.set_simulated_unread(0);
                ui.set_wa_unread(0);
                island_ui.set_wa_unread(0);
                ui.invoke_navigate(0);
                if whatsapp_only {
                    let out = std::path::PathBuf::from(std::env::var_os("RK_SHOTS").unwrap())
                        .join("whatsapp-result.txt");
                    std::fs::write(out, "WhatsApp UI OK").unwrap();
                    slint::quit_event_loop().unwrap();
                    return;
                }
                let a = state.borrow();
                let saved = Settings::read(&a.dir).unwrap();
                assert_eq!(saved.windows, a.prefs.windows);
                assert_eq!(saved.audio, a.prefs.audio);
                assert!(saved.audio.enabled);
                assert!(saved.autostart_asked);
                assert!(!saved.sidebar_collapsed);
                assert_eq!(saved.audio.presets.len(), 1);
                std::fs::write(
                    a.dir.join("windows-test.txt"),
                    format!(
                        "{} {} {}",
                        ui.get_pin_key(),
                        ui.get_drag_ok(),
                        ui.get_keys_ok()
                    ),
                )
                .unwrap();
                let out = std::path::PathBuf::from(std::env::var_os("RK_SHOTS").unwrap())
                    .join("result.txt");
                std::fs::write(
                    out,
                    format!(
                        "OK; tray={}; testdir={}",
                        a.native.tray_ok,
                        a.dir.display()
                    ),
                )
                .unwrap();
                slint::quit_event_loop().unwrap()
            }
            _ => {}
        }
    });
    timer
}
