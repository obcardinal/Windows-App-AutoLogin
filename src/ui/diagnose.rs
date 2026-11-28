#[cfg(feature = "diagnostics-ui")]
use crate::app::AutoLoginApp;
#[cfg(feature = "diagnostics-ui")]
use crate::ui::theme;
#[cfg(feature = "diagnostics-ui")]
use eframe::egui;

#[cfg(feature = "diagnostics-ui")]
pub fn show(ui: &mut egui::Ui, app: &mut AutoLoginApp) {
    theme::page_header(
        ui,
        "Diagnose",
        "Inspect Windows App windows and accessibility elements on macOS.",
        |ui| {
            if ui
                .add_enabled(
                    !app.runtime_status_running,
                    theme::secondary_button("Refresh Status"),
                )
                .clicked()
            {
                start_runtime_status(app);
            }
            if ui
                .add_enabled(
                    !app.diagnose_running,
                    theme::primary_button("Run Diagnosis"),
                )
                .clicked()
            {
                start_diagnosis(app);
            }
            let can_copy = !app.diagnose_running
                && !app.diagnose_result.is_empty()
                && !app.diagnose_result.starts_with("Running diagnosis");
            if ui
                .add_enabled(can_copy, theme::secondary_button("Copy Output"))
                .clicked()
            {
                ui.ctx().copy_text(app.diagnose_result.clone());
                app.set_status("Diagnostic output copied");
            }
            if ui
                .add_enabled(
                    !app.diagnose_running && !app.diagnose_result.is_empty(),
                    theme::secondary_button("Clear Diagnosis"),
                )
                .clicked()
            {
                clear_diagnosis(app);
            }
        },
    );

    theme::compact_frame().show(ui, |ui| {
        ui.heading("Runtime status");
        if app.runtime_status_running {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Refreshing status...");
            });
        }
        if let Some(report) = &app.runtime_status_report {
            show_report_fields(ui, report, RUNTIME_STATUS_FIELDS);
        } else {
            ui.label(theme::muted(
                "Refresh status to inspect the bundled app identity and visible prompt state.",
            ));
        }
    });
    ui.add_space(8.0);

    theme::compact_frame().show(ui, |ui| {
        ui.heading("Last fill attempt");
        if let Some(report) = &app.last_fill_report {
            show_report_fields(ui, report, LAST_FILL_FIELDS);
        } else {
            ui.label(theme::muted("No fill attempt has been reported yet."));
        }
    });
    ui.add_space(8.0);

    if app.diagnose_running {
        theme::glass_frame().show(ui, |ui| {
            ui.spinner();
            ui.label("Running diagnosis...");
            ui.label(theme::muted(
                "Reading visible windows and accessibility elements.",
            ));
        });
        ui.add_space(8.0);
    }

    let has_output =
        !app.diagnose_result.is_empty() && !app.diagnose_result.starts_with("Running diagnosis");

    if !has_output {
        theme::glass_frame().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.heading("No diagnostic output");
                ui.label(theme::muted(
                    "Run a diagnosis to inspect visible Windows App windows and controls.",
                ));
                ui.add_space(6.0);
                if ui
                    .add_enabled(
                        !app.diagnose_running,
                        theme::primary_button("Run Diagnosis"),
                    )
                    .clicked()
                {
                    start_diagnosis(app);
                }
            });
        });
        return;
    }

    theme::compact_frame().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&app.diagnose_result)
                            .monospace()
                            .color(theme::TEXT),
                    )
                    .selectable(true),
                );
            });
    });
}

#[cfg(feature = "diagnostics-ui")]
pub(crate) const RUNTIME_STATUS_FIELDS: &[&str] = &[
    "current_process_path",
    "current_bundle_id",
    "current_signing_identity",
    "current_signing_identifier",
    "current_team_id",
    "ax_trusted_for_current_process",
    "is_running_from_target_debug",
    "is_running_from_dist_app",
    "app_bundle_path",
    "executable_path",
    "windows_app_pid",
    "windows_app_bundle_id",
    "windows_app_team_id",
    "windows_app_path",
    "windows_app_frontmost",
    "prompt_context_present",
    "prompt_context_source",
    "prompt_context_age_ms",
    "prompt_context_max_age_ms",
    "prompt_context_revalidation_result",
    "prompt_detected",
    "windows_prompt_trust",
    "password_like_plain_edit_rejected",
    "password_field_reject_reason",
    "password_field_detected",
    "password_field_role",
    "password_field_description_redacted",
    "detected_email_redacted",
    "account_enabled_email_match_count",
    "account_saved_email_match_count",
    "account_match_count",
    "selected_account_id",
    "password_load_attempted",
    "password_loaded",
    "password_load_skip_reason",
    "keychain_service_name",
    "keychain_account_key",
    "keychain_process_path",
    "keychain_process_bundle_id",
    "keychain_process_signing_identifier",
    "keychain_process_team_id",
    "password_load_ms",
    "keychain_query_ms",
    "fill_method",
    "fill_status",
    "submit_method",
    "submit_status",
    "post_check_state",
    "failure_reason",
];

#[cfg(feature = "diagnostics-ui")]
pub(crate) const LAST_FILL_FIELDS: &[&str] = &[
    "ax_trusted_for_current_process",
    "current_process_path",
    "executable_path",
    "app_bundle_path",
    "current_bundle_id",
    "current_signing_identity",
    "current_signing_identifier",
    "current_team_id",
    "current_launch_kind",
    "is_running_from_target_debug",
    "is_running_from_dist_app",
    "windows_app_pid",
    "windows_app_path",
    "windows_app_bundle_id",
    "windows_app_team_id",
    "windows_app_frontmost",
    "prompt_context_present",
    "prompt_context_source",
    "prompt_context_age_ms",
    "prompt_context_max_age_ms",
    "prompt_context_revalidation_result",
    "prompt_detected",
    "windows_prompt_trust",
    "password_like_plain_edit_rejected",
    "password_field_reject_reason",
    "detected_email_redacted",
    "account_enabled_email_match_count",
    "account_saved_email_match_count",
    "account_match_count",
    "selected_account_id",
    "password_load_attempted",
    "password_loaded",
    "password_load_skip_reason",
    "password_load_ms",
    "storage_lookup_start_ms",
    "account_id_lookup_ms",
    "keychain_service_name",
    "keychain_account_key",
    "keychain_process_path",
    "keychain_process_bundle_id",
    "keychain_process_signing_identifier",
    "keychain_process_team_id",
    "keychain_query_start",
    "keychain_query_ms",
    "keychain_prompt_suspected",
    "fallback_lookup_ms",
    "zeroizing_wrap_ms",
    "total_password_load_ms",
    "keychain_error_redacted",
    "password_field_detected",
    "password_field_role",
    "password_field_description_redacted",
    "password_field_focused",
    "fill_method",
    "fill_attempted",
    "fill_status",
    "fill_duration_ms",
    "submit_method",
    "submit_attempted",
    "submit_status",
    "axpress_attempted",
    "axpress_result",
    "enter_fallback_attempted",
    "enter_fallback_result",
    "submit_duration_ms",
    "post_check_state",
    "failure_reason",
];

#[cfg(feature = "diagnostics-ui")]
fn show_report_fields(
    ui: &mut egui::Ui,
    report: &crate::debug_fill::FillAttemptReport,
    keys: &[&str],
) {
    for key in keys {
        ui.horizontal_wrapped(|ui| {
            ui.monospace(format!("{key}:"));
            ui.label(report.field(key).unwrap_or(""));
        });
    }
}

#[cfg(feature = "diagnostics-ui")]
pub(crate) fn poll_diagnosis(app: &mut AutoLoginApp) {
    if let Some(ref rx) = app.diagnose_rx {
        match rx.try_recv() {
            Ok(result) => {
                app.diagnose_result = result;
                app.diagnose_running = false;
                app.diagnose_rx = None;
                app.set_status("Diagnosis complete");
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                app.diagnose_result = "Diagnostic failed: worker stopped unexpectedly".to_string();
                app.diagnose_running = false;
                app.diagnose_rx = None;
                app.set_status("Diagnosis failed");
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
}

#[cfg(feature = "diagnostics-ui")]
fn clear_diagnosis(app: &mut AutoLoginApp) {
    app.diagnose_result.clear();
    app.diagnose_rx = None;
    app.diagnose_running = false;
    app.set_status("Diagnosis cleared");
}

#[cfg(feature = "diagnostics-ui")]
pub(crate) fn poll_runtime_status(app: &mut AutoLoginApp) {
    if let Some(ref rx) = app.runtime_status_rx {
        match rx.try_recv() {
            Ok(report) => {
                app.runtime_status_report = Some(report);
                app.runtime_status_running = false;
                app.runtime_status_rx = None;
                app.set_status("Runtime status refreshed");
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                app.runtime_status_running = false;
                app.runtime_status_rx = None;
                app.set_status("Runtime status failed");
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
}

#[cfg(feature = "diagnostics-ui")]
fn start_diagnosis(app: &mut AutoLoginApp) {
    app.diagnose_running = true;
    app.diagnose_result = "Running diagnosis, please wait...".to_string();

    let (tx, rx) = std::sync::mpsc::channel();
    app.diagnose_rx = Some(rx);
    std::thread::spawn(move || {
        let _ = tx.send(diagnosis_output());
    });
}

#[cfg(feature = "diagnostics-ui")]
pub(crate) fn diagnosis_output() -> String {
    use windows_app_autologin::diagnose::{cap_diagnostic_output, run_for_app};
    match run_for_app(crate::config::TARGET_APP_NAME) {
        Ok(report) => cap_diagnostic_output(report.to_plaintext()),
        Err(error) => format!("Diagnostic failed: {error}"),
    }
}

#[cfg(feature = "diagnostics-ui")]
pub(crate) fn start_runtime_status(app: &mut AutoLoginApp) {
    app.runtime_status_running = true;

    let (tx, rx) = std::sync::mpsc::channel();
    app.runtime_status_rx = Some(rx);
    let settings = app.config.settings.clone();
    let accounts = app.config.accounts.clone();

    std::thread::spawn(move || {
        let report = crate::debug_fill::runtime_status_report(&settings, &accounts);
        let _ = tx.send(report);
    });
}

#[cfg(all(test, feature = "diagnostics-ui"))]
mod tests {
    use super::poll_runtime_status;
    use crate::app::AutoLoginApp;
    use crate::background::WorkerInvalidator;
    use crate::models::{AppConfig, Tab};
    use std::sync::mpsc::channel as std_channel;
    use tokio::sync::mpsc::channel as tokio_channel;

    #[test]
    fn report_values_flow_after_the_key_and_wrap_to_the_left_margin() {
        use eframe::egui;
        let value = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";
        for (width, key, expected_key_rows, starts_beside_key) in [
            (200.0, "fill_status", 1, true),
            (90.0, "fill_status", 2, false),
            (130.0, "password_lookup_start_ms", 3, true),
        ] {
            let ctx = egui::Context::default();
            crate::ui::theme::apply(&ctx);
            let report = crate::debug_fill::FillAttemptReport {
                fields: vec![(key.into(), value.into())],
                success: false,
                failure_reason: None,
            };
            let output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                super::show_report_fields(ui, &report, &[key, "next"]);
            });
            let rows = |label: &str| {
                let text = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => Some(text),
                        _ => None,
                    })
                    .unwrap();
                text.galley
                    .rows
                    .iter()
                    .filter(|row| !row.glyphs.is_empty())
                    .map(|row| {
                        (
                            row.rect_without_leading_space()
                                .translate(text.pos.to_vec2()),
                            row.glyphs.iter().map(|g| g.chr).collect::<String>(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            let key_rows = rows(&format!("{key}:"));
            let value_rows = rows(value);
            assert_eq!(key_rows.len(), expected_key_rows);
            let left = key_rows[0].0.left();
            let key_end = key_rows.last().unwrap().0;
            let first_value = value_rows[0].0;
            assert_eq!(value_rows[0].1.trim_end(), "alpha beta");
            if starts_beside_key {
                assert_eq!(first_value.top(), key_end.top());
                assert!(first_value.left() > key_end.right());
            } else {
                assert_eq!(first_value.left(), left);
                assert!(first_value.top() >= key_end.bottom());
            }
            assert!(
                value_rows.len() > 1 && value_rows[1..].iter().all(|(row, _)| row.left() == left)
            );
            let next = rows("next:")[0].0;
            assert_eq!(next.left(), left);
            assert!(next.top() >= value_rows.last().unwrap().0.bottom());
        }
    }

    #[test]
    fn wide_header_moves_actions_to_the_trailing_edge() {
        use crate::ui::theme;
        use eframe::egui;

        let mut app = diagnostics_app();
        for width in [552.0, 689.0, 690.0, 960.0] {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 500.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .frame(theme::content_frame())
                    .show_inside(ui, |ui| super::show(ui, &mut app));
            });
            let position = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.visual_bounding_rect().center())
                        }
                        _ => None,
                    })
                    .expect("visible diagnostic header control")
            };
            let refresh = position("Refresh Status");
            let run = position("Run Diagnosis");
            assert_eq!(refresh.x > run.x, width >= 690.0, "header at {width} pt");
        }
    }

    fn diagnostics_app() -> AutoLoginApp {
        let (worker_tx, _worker_rx) = tokio_channel(8);
        let (_worker_event_tx, worker_event_rx) = tokio_channel(8);
        let (_tray_tx, tray_rx) = std_channel();
        AutoLoginApp::new(
            worker_tx,
            WorkerInvalidator::new().pause_latch(),
            tray_rx,
            worker_event_rx,
            AppConfig::default(),
            true,
            Tab::Diagnose,
        )
    }

    #[test]
    fn narrow_header_keeps_accessible_action_bounds_beyond_the_viewport() {
        use eframe::egui;
        let mut app = diagnostics_app();
        app.diagnose_result = "fixture output".into();
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        ctx.enable_accesskit();
        let mut draw = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(270.0, 500.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .frame(crate::ui::theme::content_frame())
                    .show_inside(ui, |ui| super::show(ui, &mut app));
            })
        };
        let tree = draw(vec![]).platform_output.accesskit_update.unwrap();
        let bounds = |label: &str| {
            tree.nodes
                .iter()
                .find_map(|(_, node)| (node.label() == Some(label)).then(|| node.bounds().unwrap()))
                .unwrap()
        };
        let copy = bounds("Copy Output");
        let clear = bounds("Clear Diagnosis");
        assert!(copy.x0 < 270.0 && copy.x1 > 270.0 && clear.x0 > 270.0);
        assert_eq!(copy.y0, clear.y0);
        let point = egui::pos2(264.0, ((copy.y0 + copy.y1) / 2.0) as f32);
        let click = |pressed| egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        draw(vec![egui::Event::PointerMoved(point), click(true)]);
        let release = draw(vec![click(false)]);
        assert!(release.platform_output.commands.iter().any(|command|
            matches!(command, egui::OutputCommand::CopyText(value) if value == "fixture output")));
    }

    #[test]
    fn triple_click_copies_just_the_clicked_report_line() {
        use eframe::egui;
        let text = "first row\n🦊 second row\nlast row";
        for (index, expected) in [(3, "first row"), (16, "🦊 second row"), (26, "last row")] {
            let ctx = egui::Context::default();
            let draw = |time, events| {
                ctx.run_ui(
                    egui::RawInput {
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.add(egui::Label::new(text).selectable(true));
                    },
                )
            };
            let output = draw(0.0, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| {
                    let egui::Shape::Text(label) = &shape.shape else {
                        return None;
                    };
                    Some(
                        label.pos
                            + label
                                .galley
                                .pos_from_cursor(egui::text::CCursor::new(index))
                                .center()
                                .to_vec2(),
                    )
                })
                .unwrap();
            for step in 0..6 {
                draw(
                    0.02 * (step + 1) as f64,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: step % 2 == 0,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            let copied = draw(0.2, vec![egui::Event::Copy]).platform_output.commands;
            assert!(copied.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(value) if value == expected)), "{copied:?}");
        }
    }

    #[test]
    fn refreshing_a_diagnostic_value_keeps_its_selected_character_offsets() {
        use eframe::egui;
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let draw = |value: &str, events| {
            let report = crate::debug_fill::FillAttemptReport {
                fields: vec![("status".into(), value.into())],
                success: false,
                failure_reason: None,
            };
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    super::show_report_fields(ui, &report, &["status"]);
                },
            )
        };
        let output = draw("ready", vec![]);
        let (from, to) = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "ready" => {
                    let pos = |index| {
                        text.pos
                            + text
                                .galley
                                .pos_from_cursor(egui::text::CCursor::new(index))
                                .center()
                                .to_vec2()
                    };
                    Some((pos(1), pos(4)))
                }
                _ => None,
            })
            .unwrap();
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        draw(
            "ready",
            vec![egui::Event::PointerMoved(from), press(from, true)],
        );
        draw("ready", vec![egui::Event::PointerMoved(to)]);
        draw("ready", vec![press(to, false)]);
        for (value, expected) in [
            ("ready", "ead"),
            ("x🦊yz!", "🦊yz"),
            ("no", "o"),
            ("again", "gai"),
        ] {
            let copied = draw(value, vec![egui::Event::Copy])
                .platform_output
                .commands;
            assert!(copied.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text == expected)),
                "{value}: {copied:?}");
        }
    }

    #[test]
    fn runtime_status_disconnect_clears_running_state() {
        let mut app = diagnostics_app();
        let (tx, rx) = std_channel();
        drop(tx);
        app.runtime_status_running = true;
        app.runtime_status_rx = Some(rx);

        poll_runtime_status(&mut app);

        assert!(!app.runtime_status_running);
        assert!(app.runtime_status_rx.is_none());
        assert!(app
            .status_message
            .as_ref()
            .is_some_and(|(message, _)| message == "Runtime status failed"));
    }
}
