// Built only with --features ui-test. This uses a temporary database, never
// starts other applications, and never enables the clipboard or usage monitor.
use super::*;
use slint::Model;

fn click(ui: &MainWindow, x: f32, y: f32) {
    use slint::platform::{PointerEventButton, WindowEvent as E};
    let position = slint::LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    for event in [
        E::PointerMoved { position },
        E::PointerPressed { position, button },
        E::PointerReleased { position, button },
    ] {
        ui.window().dispatch_event(event);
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
    let step = std::cell::Cell::new(0);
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
                snapshot(&ui, "ai-empty-wide");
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
                ui.set_ai_inspector_open(true);
            }
            47 => {
                let _ = state.borrow_mut().poll_ai(&ui);
                if let Some(m) = ui.get_ai_messages().iter().last() {
                    ui.invoke_ai_toggle_trace(m.id);
                }
                snapshot(&ui, "ai-chat-inspector");
                ui.set_ai_draft("/".into());
                ui.invoke_ai_draft_changed("/".into());
            }
            48 => {
                snapshot(&ui, "ai-slash");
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
                ui.set_ai_inspector_open(true);
                island_ui.set_alert_active(false);
                island_ui.set_mode(2);
                island_ui.set_ai_quick_open(true);
                island_ui.set_ai_quick_reply(
                    "Fokus: 1j 18m dari target 8j, masih berjalan.\nTugas aktif: Tes Buta Warna, Tes DISC, Tes IST.\nPC: CPU 34%, RAM 72%, GPU 11%, disk 0%; WiFi 0 Mbps.\nAudio latar mati, tema gelap.\nBaris tambahan 5 untuk uji scroll.\nBaris tambahan 6 untuk uji batas bawah.".into(),
                );
                state.borrow_mut().sync_island(&ui, true);
            }
            53 => {
                snapshot(&ui, "v21-ai-dark");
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
                ui.set_ai_inspector_open(true);
                ui.invoke_navigate(13);
            }
            59 => {
                snapshot(&ui, "resp-940-ai-overlay");
                ui.set_ai_inspector_open(false);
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
                ui.set_ai_inspector_open(true);
                ui.invoke_navigate(13);
            }
            69 => {
                snapshot(&ui, "resp-1280-ai-light");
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
                // v0.30.0 Jaringan: Light 1280x720 + Tools Hub card
                ui.invoke_navigate(14);
            }
            74 => {
                snapshot(&ui, "v30-tools-hub-light");
                let mut samples=Vec::new();
                for _ in 0..8 {
                    let start=Instant::now();
                    ui.invoke_navigate(16);
                    ui.invoke_net_refresh();
                    assert_eq!(ui.get_net_hotspot_clients(), 2);
                    assert!(ui.get_net_hotspot_on());
                    samples.push(start.elapsed().as_micros());
                    ui.invoke_navigate(14);
                }
                let started=Instant::now();
                ui.invoke_navigate(16);
                let _=ui.window().take_snapshot().unwrap();
                let elapsed=started.elapsed();
                let out=std::path::PathBuf::from(std::env::var_os("RK_SHOTS").unwrap()).join("network-perf.txt");
                std::fs::write(out, format!("nav_and_refresh_us={samples:?} rendered={elapsed:?}")).unwrap();
                assert!(samples.iter().all(|v|*v<500_000));
                ui.set_net_tab(0);
            }
            75 => {
                snapshot(&ui, "v30-net-summary-light");
                ui.set_net_activity_mode(1);
                ui.set_net_tab(2);
            }
            76 => {
                snapshot(&ui, "v30-net-flows-light");
                ui.set_net_tab(1);
            }
            77 => {
                snapshot(&ui, "v30-net-devices-light");
                ui.invoke_net_request_consent("conn-hpb-sim".into());
            }
            78 => {
                snapshot(&ui, "v30-net-consent-modal");
                ui.invoke_net_cancel_consent();
                assert!(!ui.get_net_consent_open());
                let before=ui.get_net_active_count();
                ui.invoke_net_request_consent("conn-hpb-sim".into());
                assert!(ui.get_net_consent_open());
                ui.invoke_net_confirm_consent();
                assert!(!ui.get_net_consent_open());
                assert_eq!(ui.get_net_active_count(),before+1);
                let granted=ui.get_net_clients().row_data(1).unwrap();
                assert!(granted.authorized && granted.recording);
                assert!(state.borrow().net.list_history().iter().any(|s|s.connection_id=="conn-hpb-sim" && s.ended_at.is_none()));
                snapshot(&ui, "v311-net-consent-granted");
                ui.invoke_net_revoke_client("conn-hpb-sim".into());
                assert_eq!(ui.get_net_active_count(),before);
                assert!(!ui.get_net_clients().row_data(1).unwrap().authorized);
                assert!(state.borrow().net.list_history().iter().any(|s|s.connection_id=="conn-hpb-sim" && s.ended_at.is_some()));
                ui.set_net_inspector_tab(2);
                ui.set_net_archive_mode(1);
                ui.set_net_tab(3);
                let pkts = ui.get_net_packets();
                assert!(pkts.row_count() >= 1);
                let first_id = pkts.row_data(0).unwrap().id;
                ui.invoke_net_select_packet(first_id);
            }
            79 => {
                snapshot(&ui, "v30-net-packets-hex-light");
                ui.set_net_archive_mode(0);
                ui.set_net_tab(3);
            }
            80 => {
                snapshot(&ui, "v30-net-history-light");
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
                ui.invoke_set_theme_mode(1);
                ui.set_net_tab(0);
            }
            81 => {
                snapshot(&ui, "v30-net-summary-dark-940");
                ui.set_net_tab(1);
            }
            82 => {
                assert_eq!(ui.get_net_hotspot_from().as_str(), "36.0 MB");
                assert_eq!(ui.get_net_hotspot_to().as_str(), "480.0 MB");
                assert!(ui.get_net_hotspot_since().starts_with("Sejak "));
                snapshot(&ui, "v30-net-hotspot-dark-940");
                ui.set_net_activity_mode(0);
                ui.set_net_tab(2);
            }
            83 => {
                snapshot(&ui, "v30-net-domains-dark-940");
                ui.set_net_disc_provider("OpenAI · gpt-4o-mini · https://api.openai.com/v1".into());
                ui.set_net_disc_purpose("Menjelaskan nama tujuan pada koneksi HP A".into());
                ui.set_net_disc_summary("HP A · UDP · Port 443".into());
                ui.set_net_disc_snippet("media.example (sni)".into());
                ui.set_net_disc_local("Nama asli HP, IP, MAC, isi HEX, dan arsip lainnya.".into());
                ui.set_net_disclosure_open(true);
            }
            84 => {
                snapshot(&ui, "v30-net-ai-disclosure-modal");
                ui.set_net_disclosure_open(false);
                // Test stop recording keeps hotspot ON!
                ui.invoke_net_stop_recording();
                assert_eq!(ui.get_net_active_count(), 0);
                assert!(ui.get_net_hotspot_on());
                ui.invoke_navigate(13);
            }
            85 => {
                snapshot(&ui, "v30-ai-privacy-dark-940");
                ui.invoke_navigate(16);
                ui.set_net_archive_mode(0);
                ui.set_net_tab(3);
            }
            86 => {
                snapshot(&ui, "v311-net-history-dark-940");
                ui.invoke_navigate(12);
                ui.set_keylog_tab(1);
            }
            87 => {
                snapshot(&ui, "v311-keylog-raw-dark-940");
                ui.invoke_navigate(11);
                ui.set_disk_tab(1);
                ui.set_disk_selected_path("C:\\Users\\kuron\\Documents\\Proyek_Film_Dokumenter_Final_Cut_4K\\video_master.mkv".into());
                ui.set_disk_selected_size("14.2 GB".into());
                ui.set_disk_selected_alloc("14.2 GB".into());
            }
            88 => {
                snapshot(&ui, "v311-disk-files-dock-940");
                ui.invoke_set_theme_mode(0);
                ui.invoke_navigate(15);
            }
            89 => {
                snapshot(&ui, "v311-about-light-940");
                ui.invoke_set_theme_mode(1);
                ui.window().set_size(slint::LogicalSize::new(1600., 900.));
                ui.invoke_navigate(0);
            }
            90 => {
                snapshot(&ui, "v311-home-dark-1600");
                // v0.33.0 Jaringan 4-tab redesign QA (multi-size dark & light + drawers + 3-tab inspector + protocol filters)
                ui.invoke_navigate(16);
                ui.set_net_home_tech_open(false);
                ui.set_net_tab(0);
                ui.window().set_size(slint::LogicalSize::new(1600., 900.));
                ui.invoke_set_theme_mode(0);
            }
            91 => {
                snapshot(&ui, "v33-net-home-1600-light");
                ui.invoke_set_theme_mode(1);
                ui.window().set_size(slint::LogicalSize::new(1280., 720.));
                ui.set_net_home_tech_open(true);
                ui.set_net_tab(0);
            }
            92 => {
                snapshot(&ui, "v33-net-home-tech-1280-dark");
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
                ui.set_net_home_tech_open(false);
                ui.set_net_tab(0);
            }
            93 => {
                snapshot(&ui, "v33-net-home-940-dark");
                ui.window().set_size(slint::LogicalSize::new(1280., 720.));
                ui.invoke_set_theme_mode(0);
                ui.set_net_tab(1);
            }
            94 => {
                snapshot(&ui, "v33-net-devices-1280-light");
                ui.invoke_set_theme_mode(1);
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
                ui.set_net_tab(1);
            }
            95 => {
                snapshot(&ui, "v33-net-devices-940-dark");
                ui.window().set_size(slint::LogicalSize::new(1280., 720.));
                ui.set_net_activity_filter_open(false);
                ui.set_net_activity_drawer_open(false);
                ui.set_net_activity_mode(0);
                ui.set_net_tab(2);
            }
            96 => {
                snapshot(&ui, "v33-net-activity-domains-1280-dark");
                let d_id = ui.get_net_domains().row_data(0).unwrap().id;
                ui.invoke_net_open_domain_detail(d_id);
                assert!(ui.get_net_activity_drawer_open());
            }
            97 => {
                snapshot(&ui, "v33-net-activity-drawer-1280-dark");
                ui.set_net_activity_drawer_open(false);
                ui.set_net_activity_mode(1);
                ui.set_net_activity_filter_open(true);
            }
            98 => {
                snapshot(&ui, "v33-net-activity-flows-1280-dark");
                ui.set_net_activity_filter_open(false);
                ui.set_net_history_pick_mode(false);
                ui.set_net_history_menu_sid("".into());
                ui.set_net_archive_mode(0);
                ui.set_net_tab(3);
            }
            99 => {
                snapshot(&ui, "v33-net-archive-sessions-1280-dark");
                ui.set_net_history_pick_mode(true);
                let first_sid = ui.get_net_history().row_data(0).unwrap().session_id;
                ui.invoke_net_toggle_session_select(first_sid.clone());
                ui.set_net_history_menu_sid(first_sid);
            }
            100 => {
                snapshot(&ui, "v33-net-archive-pick-menu-1280-dark");
                ui.set_net_history_menu_sid("".into());
                ui.set_net_history_pick_mode(false);
                ui.invoke_net_clear_session_select();
                ui.set_net_inspector_tab(0);
                ui.set_net_archive_mode(1);
                ui.invoke_net_tab_changed(3);
                // Verify initial lazy page cap + total >= 140 + cursor load_more works!
                assert!(ui.get_net_packets_total() >= 140, "expected >=140 seeded packets, got {}", ui.get_net_packets_total());
                assert!(ui.get_net_packets().row_count() <= 50, "expected lazy initial page <=50");
                assert!(ui.get_net_packets_has_more());
                let before = ui.get_net_packets().row_count();
                ui.invoke_net_load_more(5);
                assert!(ui.get_net_packets().row_count() > before, "load_more must append packets");
                // Verify protocol filtering (HTTPS, HTTPS+HTTP multi-select, ARP)
                ui.invoke_net_toggle_proto_filter("HTTPS".into());
                assert!(ui.get_net_packets().row_count() >= 1);
                for i in 0..ui.get_net_packets().row_count() {
                    assert_eq!(ui.get_net_packets().row_data(i).unwrap().app_proto.as_str(), "HTTPS");
                }
                ui.invoke_net_toggle_proto_filter("HTTP".into());
                let mut saw_http = false;
                let mut saw_https = false;
                for i in 0..ui.get_net_packets().row_count() {
                    match ui.get_net_packets().row_data(i).unwrap().app_proto.as_str() {
                        "HTTP" => saw_http = true,
                        "HTTPS" => saw_https = true,
                        _ => {}
                    }
                }
                assert!(saw_http && saw_https, "multi-select HTTP+HTTPS must include both");
                // Select an HTTP packet to verify Cookie/Authorization masking in dissector tree AND plain summary!
                let http_id = (0..ui.get_net_packets().row_count())
                    .filter_map(|i| ui.get_net_packets().row_data(i))
                    .find(|p| p.app_proto.as_str() == "HTTP")
                    .unwrap()
                    .id;
                ui.invoke_net_select_packet(http_id);
                let plain = ui.get_net_selected_pkt_plain();
                assert!(!plain.is_empty(), "plain summary must be populated");
                assert!(!plain.contains("rahasia123"), "Cookie secret leaked into plain summary!");
                assert!(!plain.contains("secret999"), "Authorization secret leaked into plain summary!");
                let mut saw_masked = false;
                for i in 0..ui.get_net_dissect_rows().row_count() {
                    let row = ui.get_net_dissect_rows().row_data(i).unwrap();
                    assert!(!row.value.contains("rahasia123"), "Cookie secret leaked into UI tree!");
                    assert!(!row.value.contains("secret999"), "Authorization secret leaked into UI tree!");
                    if row.value.contains("disembunyikan") || row.value.contains("***") || row.value.contains("tersamarkan") {
                        saw_masked = true;
                    }
                }
                assert!(saw_masked, "expected masked HTTP sensitive header in dissector tree");
            }
            101 => {
                snapshot(&ui, "v33-net-packets-summary-1280-dark");
                ui.set_net_inspector_tab(1);
            }
            102 => {
                snapshot(&ui, "v33-net-packets-layers-1280-dark");
                ui.set_net_inspector_tab(2);
                ui.set_net_proto_popover_open(true);
            }
            103 => {
                snapshot(&ui, "v33-net-packets-hex-popover-1280-dark");
                ui.set_net_proto_popover_open(false);
                ui.invoke_net_reset_filters();
                ui.invoke_net_toggle_proto_filter("ARP".into());
                assert!(ui.get_net_packets().row_count() >= 1);
                assert!(!ui.get_net_packets().row_data(0).unwrap().src_mac.is_empty());
                ui.invoke_net_reset_filters();
                let pid = ui.get_net_selected_pkt_id();
                ui.invoke_set_theme_mode(0);
                ui.invoke_net_open_packet_modal(pid);
            }
            104 => {
                snapshot(&ui, "v33-net-packets-modal-1280-light");
                ui.invoke_net_close_packet_modal();
                ui.invoke_set_theme_mode(1);
                ui.invoke_net_open_delete();
            }
            105 => {
                snapshot(&ui, "v33-net-delete-modal-dark");
                ui.invoke_net_delete_cancel();
                ui.window().set_size(slint::LogicalSize::new(940., 644.));
                ui.set_net_inspector_tab(0);
                ui.set_net_archive_mode(1);
                ui.invoke_net_tab_changed(3);
            }
            106 => {
                snapshot(&ui, "v33-net-packets-940-dark");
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
