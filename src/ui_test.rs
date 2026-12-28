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
                ui.set_draft_body("Bandingkan target kuartal ini.".into());
                ui.set_draft_tag("Kerja".into());
                ui.invoke_task_due_preset("today".into());
                ui.set_draft_star(true);
                ui.invoke_command("save".into());
                ui.invoke_create(ALARM);
                ui.set_draft_title("Kirim ringkasan rapat".into());
                ui.invoke_reminder_preset("30".into());
                ui.set_draft_repeat(1);
                ui.invoke_command("save".into());
                ui.invoke_create(NOTE);
                ui.set_draft_title("Ide untuk minggu depan".into());
                ui.set_draft_tag("Ide".into());
                ui.set_draft_star(true);
                ui.set_draft_body(
                    "# Agenda\n- [ ] Siapkan daftar pertanyaan\n- [x] Tinjau draf anggaran".into(),
                );
                ui.invoke_command("save".into());
                ui.set_toast("".into());
                ui.set_toast_action_label("".into());
            }
            1 => {
                snapshot(&ui, "home");
                click(&ui, 90., 133.);
                assert_eq!(ui.get_page(), 1);
                assert_eq!(ui.get_items().row_count(), 6);
                let row = ui.get_items().row_data(0).unwrap();
                assert!(row.star && row.checkable);
                click(&ui, 253., 257.);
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
                // Find the pinned note item inside the unified Agenda list and open its unified editor.
                let items = ui.get_items();
                let note_row = (0..items.row_count())
                    .map(|idx| items.row_data(idx).unwrap())
                    .find(|r| r.title == "Ide untuk minggu depan")
                    .unwrap();
                ui.invoke_action("edit".into(), note_row);
                ui.invoke_note_insert("task".into());
                assert_eq!(ui.get_note_check_total(), 2);
                snapshot(&ui, "composer-edit");
                ui.invoke_note_preview_toggle();
            }
            5 => {
                snapshot(&ui, "notes");
                ui.set_popup(0);
                ui.invoke_create(4);
                ui.set_draft_title("Evaluasi mingguan".into());
                ui.set_draft_body("Cek progres proyek dan kirim ringkasan.".into());
                ui.invoke_draft_edited();
                ui.set_draft_repeat(2);
            }
            6 => {
                snapshot(&ui, "alarm");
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
            }
            8 => {
                snapshot(&ui, "settings");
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
                assert!(!ui.get_use_shift());
                ui.invoke_windows_change("gap".into(), 14);
                assert_eq!(ui.get_layout_gap(), 14);
                ui.window().set_size(slint::LogicalSize::new(1110., 742.));
            }
            16 => {
                snapshot(&ui, "zones-grid");
                ui.invoke_windows_change("layout".into(), 3);
                ui.invoke_windows_change("shift".into(), 1);
                ui.invoke_windows_change("gap".into(), 8);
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
                ui.invoke_note_insert("task".into());
                let b = ui.get_draft_body();
                ui.set_draft_body(format!("{b}Tinjau progres mingguan").into());
                ui.invoke_note_insert("task".into());
                ui.set_draft_dirty(false);
            }
            21 => {
                snapshot(&ui, "composer-dark");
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
                state.borrow_mut().sync_island(&ui, true);
            }
            29 => {
                snapshot_win(island_ui.window(), "island-now-media");
                state.borrow_mut().focus.toggle(Instant::now());
                state.borrow_mut().sync_island(&ui, true);
            }
            30 => {
                snapshot_win(island_ui.window(), "island-now-both");
                state.borrow_mut().prefs.island_show_media = false;
                state.borrow_mut().sync_island(&ui, true);
            }
            31 => {
                snapshot_win(island_ui.window(), "island-now-focus");
                state.borrow_mut().prefs.island_show_media = true;
                state.borrow_mut().focus.toggle(Instant::now());
                ui.set_popup(4);
            }
            32 => {
                snapshot(&ui, "autostart-dark");
                ui.invoke_autostart_answer(false);
                ui.invoke_set_theme_mode(0);
                // Populate sample Disk Analyzer scan to visually verify WizTree-style UI.
                {
                    let mut a = state.borrow_mut();
                    a.refresh_disk_drives(&ui);
                    let mk = |parent: Option<usize>, ch: Vec<usize>, name: &str, path: &str, ext: &str, size: u64, is_dir: bool| disk::DiskNode {
                        parent, children: ch, name: name.into(), path: path.into(), ext: ext.into(),
                        size, files: u64::from(!is_dir), folders: 0, modified_unix: 1798400000, is_dir,
                    };
                    let nodes = vec![
                        mk(None, vec![1, 2, 3, 4], "C:\\", "C:\\", "", 0, true),
                        mk(Some(0), vec![5], "Users", "C:\\Users", "", 0, true),
                        mk(Some(0), vec![12, 13, 14], "Program Files", "C:\\Program Files", "", 0, true),
                        mk(Some(0), vec![15, 16], "Windows", "C:\\Windows", "", 0, true),
                        mk(Some(0), vec![], "pagefile.sys", "C:\\pagefile.sys", ".sys", 16 * 1024 * 1024 * 1024, false),
                        mk(Some(1), vec![6, 7, 8, 9, 17], "kuron", "C:\\Users\\kuron", "", 0, true),
                        mk(Some(5), vec![10, 11], "Videos", "C:\\Users\\kuron\\Videos", "", 0, true),
                        mk(Some(5), vec![], "Arsip_Kerja_2026.zip", "C:\\Users\\kuron\\Arsip_Kerja_2026.zip", ".zip", 24 * 1024 * 1024 * 1024, false),
                        mk(Some(5), vec![], "Dokumentasi.pdf", "C:\\Users\\kuron\\Dokumentasi.pdf", ".pdf", 18 * 1024 * 1024 * 1024, false),
                        mk(Some(5), vec![], "cache_bundle.db", "C:\\Users\\kuron\\cache_bundle.db", ".db", 12 * 1024 * 1024 * 1024, false),
                        mk(Some(6), vec![], "Proyek_Film_4K.mp4", "C:\\Users\\kuron\\Videos\\Proyek_Film_4K.mp4", ".mp4", 36 * 1024 * 1024 * 1024, false),
                        mk(Some(6), vec![], "B_Roll_RAW.mkv", "C:\\Users\\kuron\\Videos\\B_Roll_RAW.mkv", ".mkv", 18 * 1024 * 1024 * 1024, false),
                        mk(Some(2), vec![], "Editor_Suite.exe", "C:\\Program Files\\Editor_Suite.exe", ".exe", 34 * 1024 * 1024 * 1024, false),
                        mk(Some(2), vec![], "Aset_Foto.psd", "C:\\Program Files\\Aset_Foto.psd", ".psd", 20 * 1024 * 1024 * 1024, false),
                        mk(Some(2), vec![], "Foto_Liburan.jpg", "C:\\Program Files\\Foto_Liburan.jpg", ".jpg", 12 * 1024 * 1024 * 1024, false),
                        mk(Some(3), vec![], "kernel_bundle.dll", "C:\\Windows\\kernel_bundle.dll", ".dll", 24 * 1024 * 1024 * 1024, false),
                        mk(Some(3), vec![], "WinSxS_pkg.cab", "C:\\Windows\\WinSxS_pkg.cab", ".cab", 14 * 1024 * 1024 * 1024, false),
                        mk(Some(5), vec![18], "wsl", "C:\\Users\\kuron\\wsl", "", 0, true),
                        mk(Some(17), vec![], "ext4.vhdx", "C:\\Users\\kuron\\wsl\\ext4.vhdx", ".vhdx", 44 * 1024 * 1024 * 1024, false),
                    ];
                    let res = disk::finalize_scan("C:\\".into(), nodes, 1420, false);
                    a.disk_zoom_idx = 0;
                    a.disk_expanded.clear();
                    a.disk_expanded.insert(1);
                    a.disk_expanded.insert(5);
                    a.disk_scan = Some(res);
                    a.sync_disk_views(&ui);
                    ui.set_disk_selected_path("C:\\Users\\kuron\\Videos\\Proyek_Film_4K.mp4".into());
                    ui.set_disk_selected_size("36.0 GB".into());
                    ui.set_disk_selected_color(slint::Color::from_rgb_u8(224, 108, 117));
                    ui.set_disk_selected_is_dir(false);
                }
                ui.invoke_set_theme_mode(1);
                ui.set_disk_tab(0);
                ui.invoke_navigate(11);
            }
            33 => {
                snapshot(&ui, "disk-split");
                ui.set_disk_tab(1);
            }
            34 => {
                snapshot(&ui, "disk-files");
                ui.set_disk_tab(2);
            }
            35 => {
                snapshot(&ui, "disk-types");
                ui.invoke_set_theme_mode(0);
                let a = state.borrow();
                let saved = Settings::read(&a.dir).unwrap();
                assert_eq!(saved.windows, a.prefs.windows);
                assert_eq!(saved.audio, a.prefs.audio);
                assert!(saved.audio.enabled);
                assert!(saved.autostart_asked);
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
