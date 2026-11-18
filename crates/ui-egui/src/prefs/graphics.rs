//! Graphics preferences use the shared settings form and illustrative option cards.
use super::*;

pub(super) fn show(app: &mut SolveApp, ui: &mut egui::Ui) {
    let t = crate::theme::Tokens::get();
    ui_kit::settings_heading(ui, app.tr("prefs.graphics"), app.tr("prefs.graphics_note"));
    if let Some(note) = &app.graphics_fallback {
        ui_kit::text(ui, note, ui_kit::Text::Hint("graphics_fallback"));
    }
    if app.services.graphics_path.is_some() {
        ui_kit::settings_section(ui, "graphics_card", app.tr("prefs.graphics_card"), |ui| {
            let adapters = &app.services.graphics_adapters;
            let selected = adapters.iter().position(|(name, _)| *name == app.preferences.graphics_adapter);
            let missing = !app.preferences.graphics_adapter.is_empty() && selected.is_none();
            let current = selected.and_then(|i| adapters.get(i)).map_or(app.tr("prefs.graphics_card_auto"), |(_, label)| label.as_str());
            let mut requested = None;
            let response = ui_kit::dropdown_menu(ui, "graphics_card", current, |ui| {
                if ui_kit::list_picker(ui, "graphics_card:auto", app.tr("prefs.graphics_card_auto"), selected.is_none()).clicked() {
                    requested = Some(String::new());
                }
                for (index, (name, label)) in adapters.iter().enumerate() {
                    if ui_kit::list_picker(ui, &format!("graphics_card:{index}"), label, selected == Some(index)).clicked() {
                        requested = Some(name.clone());
                    }
                }
            });
            crate::scenario::publish_target("prefs:graphics_card", response.rect);
            if let Some(name) = requested {
                let _ = super::set(app, &json!({"graphics_adapter": name}));
            }
            ui_kit::text(ui, app.tr("prefs.graphics_card_restart"), ui_kit::Text::Hint("graphics_card_restart"));
            if missing {
                ui_kit::text(ui, app.tr("prefs.graphics_card_missing"), ui_kit::Text::Hint("graphics_card_missing"));
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        let response =
            ui.allocate_ui_with_layout(egui::vec2(t.form_card_width + t.space_24 * 2.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                let presets = ["performance", "quality", "custom"];
                let mut selected = presets.iter().position(|preset| *preset == graphics_preset(&app.preferences)).unwrap_or(2);
                let labels = [app.tr("ui.graphics_performance"), app.tr("ui.graphics_quality"), app.tr("ui.graphics_custom")];
                let changed = ui_kit::segmented(ui, &mut selected, &labels, ui_kit::Segments::default());
                if changed && let Some(preset) = presets.get(selected).filter(|preset| **preset != "custom") {
                    let _ = app.run("view.graphics_preset", json!({"preset":preset}));
                }
            });
        let rect = response.response.rect;
        crate::scenario::publish_handle("view:graphics_preset", rect.center());
        for (index, preset) in ["performance", "quality", "custom"].into_iter().enumerate() {
            crate::scenario::publish_handle(
                &format!("view:graphics_preset:{preset}"),
                egui::pos2(rect.left() + rect.width() * (index as f32 + 0.5) / 3.0, rect.center().y),
            );
        }
        response.response.on_hover_text(app.tr("ui.graphics_preset_help"));
    });
    ui_kit::text(ui, app.tr("prefs.graphics_presets_note"), ui_kit::Text::Hint("preset"));
    ui_kit::settings_section(ui, "quality", app.tr("prefs.curved_surfaces"), |ui| {
        use solidcraft_engine::doc::display_quality::DisplayQuality;
        ui_kit::text(ui, app.tr("ui.display_quality"), ui_kit::Text::Heading("display_quality"));
        let current = DisplayQuality::parse(&app.preferences.display_quality).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            for ((q, facets), note) in DisplayQuality::ALL.into_iter().zip([5, 8, 14, 64]).zip([
                "prefs.quality_fastest",
                "prefs.quality_default",
                "prefs.quality_smoother",
                "prefs.quality_slowest",
            ]) {
                if ui_kit::option_card(
                    ui,
                    crate::i18n::tr(&format!("ui.display_quality_{}", q.id())),
                    Some(app.tr(note)),
                    current == q,
                    true,
                    ui_kit::PreferenceFigure::Quality(facets),
                )
                .clicked()
                {
                    app.preferences.display_quality = q.id().into();
                }
            }
        });
        ui_kit::text(ui, app.tr("settings.display_quality_note"), ui_kit::Text::Hint("quality"));
    });
    ui_kit::settings_section(ui, "edges", app.tr("prefs.edges"), |ui| {
        ui.horizontal(|ui| {
            ui_kit::text(ui, app.tr("ui.anti_aliasing"), ui_kit::Text::Heading("antialiasing"));
            ui_kit::settings_badge(ui, app.tr("prefs.applies_on_restart"), true);
        });
        ui.horizontal_wrapped(|ui| {
            for m in MSAA {
                let enabled = app.msaa_supported.is_empty() || app.msaa_supported.contains(&m);
                let label = if m == 1 { app.tr("ui.colour_vision_off").to_owned() } else { format!("{m}×") };
                let response = ui_kit::option_card(
                    ui,
                    &label,
                    if enabled { None } else { Some(app.tr("prefs.not_on_gpu")) },
                    app.preferences.msaa == m,
                    enabled,
                    ui_kit::PreferenceFigure::Antialiasing(m),
                )
                .on_hover_text(app.tr("settings.msaa_applies_on_restart"));
                crate::scenario::publish_target(&format!("prefs:msaa:{m}"), response.rect);
                if enabled && response.clicked() {
                    app.preferences.msaa = m;
                }
            }
        });
        ui_kit::text(ui, app.tr("prefs.anti_aliasing_note"), ui_kit::Text::Hint("msaa"));
        if app.msaa_compatibility {
            ui_kit::text(ui, app.tr("prefs.anti_aliasing_amd_dx12"), ui_kit::Text::Hint("msaa_compatibility"));
        }
        ui.add_space(t.space_6);
        ui_kit::text(ui, app.tr("ui.supersampling"), ui_kit::Text::Heading("supersampling"));
        ui.horizontal_wrapped(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(t.form_card_width - t.space_24, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                let mut selected = SUPERSAMPLING.iter().position(|f| *f == app.preferences.supersampling).unwrap_or(0);
                if ui_kit::segmented(ui, &mut selected, &[app.tr("ui.colour_vision_off"), "1.5×", "2×"], ui_kit::Segments::default())
                    && let Some(factor) = SUPERSAMPLING.get(selected)
                {
                    app.preferences.supersampling = *factor;
                }
            });
            ui.add_enabled_ui(app.preferences.supersampling > 1.0, |ui| {
                setting::supersampling_adaptive(app, ui);
            });
        });
        ui_kit::text(ui, app.tr("prefs.supersampling_brief"), ui_kit::Text::Hint("supersampling"))
            .on_hover_text(app.tr("settings.supersampling_note"));
        ui.add_space(t.space_6);
        ui_kit::text(ui, app.tr_label("Ambient occlusion"), ui_kit::Text::Heading("contact_shading"));
        ui.horizontal_wrapped(|ui| {
            for (on, label) in [(false, "ui.colour_vision_off"), (true, "prefs.contact_shading")] {
                let response = ui_kit::option_card(
                    ui,
                    app.tr(label),
                    None,
                    app.preferences.ambient_occlusion == on,
                    true,
                    ui_kit::PreferenceFigure::ContactShading(on),
                );
                if on != app.preferences.ambient_occlusion {
                    crate::scenario::publish_handle("view:ambient_occlusion", response.rect.center());
                }
                if response.clicked() {
                    let _ = app.run("view.ambient_occlusion", json!({"enabled":on}));
                }
            }
        });
        ui_kit::text(ui, app.tr("prefs.contact_shading_note"), ui_kit::Text::Hint("ao"));
    });
    studio_section(app, ui);
    ui_kit::settings_section(ui, "viewport", app.tr("prefs.viewport"), |ui| {
        let response = ui_kit::checkbox(ui, app.tr("ui.cosmetic_thread_markings"), &mut app.preferences.cosmetic_threads)
            .on_hover_text(app.tr("ui.cosmetic_thread_markings_help"));
        crate::scenario::publish_handle("prefs:cosmetic_threads", response.rect.center());
        ui.columns(2, |columns| {
            if let Some(left) = columns.get_mut(0) {
                ui_kit::checkbox(left, crate::i18n::tr_label("Grid"), &mut app.ui.show_grid);
                ui_kit::checkbox(left, crate::i18n::tr_label("Perspective view"), &mut app.ui.perspective);
                setting::show_frame_rate(app, left).on_hover_text(app.tr("settings.frame_rate_note"));
                left.add_enabled_ui(app.preferences.show_frame_rate, |ui| {
                    ui_kit::checkbox(ui, app.tr("ui.frame_rate_details"), &mut app.preferences.frame_rate_details)
                        .on_hover_text(app.tr("settings.frame_rate_details_note"));
                });
                crate::prefs::view_angles_checkbox(app, left);
                setting::reference_geometry_through_bodies(app, left).on_hover_text(app.tr("settings.reference_geometry_through_bodies_help"));
                setting::sketch_halo(app, left);
                setting::vertex_markers(app, left);
                let response = setting::mesh_triangles(app, left);
                crate::scenario::publish_rect("prefs:mesh_triangles", response.rect);
            }
            if let Some(right) = columns.get_mut(1) {
                ui_kit::checkbox(right, crate::i18n::tr_label("Ground shadow"), &mut app.ui.ground_shadow);
                right.add_enabled_ui(app.ui.show_grid, |ui| {
                    setting::grid_follows_view(app, ui);
                });
                let response = setting::measure_axis_distances(app, right);
                crate::scenario::publish_rect("prefs:measure_axis_distances", response.rect);
                response.on_hover_text(app.tr("settings.measure_axis_distances_help"));
            }
        });
        ui_kit::settings_form(ui, t.space_24 * 6.0 + t.space_6, |ui| {
            ui_kit::row(ui, app.tr_label("Visual style"), |ui| {
                let mut selected = usize::from(app.ui.visual_style.min(3));
                ui_kit::dropdown(ui, "pref_style", &mut selected, &["Shaded with edges", "Shaded", "Wireframe", "Shaded with hidden edges"]);
                app.ui.visual_style = selected as u8;
            });
        });
    });
    #[cfg(target_os = "linux")]
    ui_kit::settings_section(ui, "window_system", app.tr("ui.window_system"), |ui| window_system_row(app, ui));
    ui.horizontal(|ui| {
        ui_kit::text(ui, app.tr_label("Renderer"), ui_kit::Text::Inline);
        let renderer = match (&app.viewport.gpu, &app.help.gpu) {
            (Some(_), Some(g)) => {
                ui_kit::settings_badge(ui, "GPU", false);
                g.to_owned()
            }
            (Some(_), None) => "GPU".into(),
            _ => crate::i18n::tr("prefs.cpu").into(),
        };
        ui_kit::text(ui, &renderer, ui_kit::Text::Inline);
    });
}

/// Nuclear Graphite Studio: the viewport preset's own controls, and a way back to it. Shadows,
/// ambient occlusion, edges and the grid are the view's existing settings, shown here too.
fn studio_section(app: &mut SolveApp, ui: &mut egui::Ui) {
    let t = crate::theme::Tokens::get();
    ui_kit::settings_section(ui, "studio", app.tr("prefs.studio"), |ui| {
        let on = app.preferences.viewport_background == crate::theme::ViewportBackground::NuclearStudio;
        if !on {
            ui_kit::text(ui, app.tr("prefs.studio_off_note"), ui_kit::Text::Hint("studio_off"));
        }
        ui.add_enabled_ui(on, |ui| {
            setting::studio_gradient(app, ui);
            setting::studio_light(app, ui);
            ui.columns(2, |columns| {
                if let Some(left) = columns.get_mut(0) {
                    setting::studio_ground(app, left);
                    ui_kit::checkbox(left, crate::i18n::tr_label("Ground shadow"), &mut app.ui.ground_shadow);
                }
                if let Some(right) = columns.get_mut(1) {
                    ui_kit::checkbox(right, app.tr("prefs.contact_shading"), &mut app.preferences.ambient_occlusion);
                    let mut edges = matches!(app.ui.visual_style, 0 | 3);
                    if ui_kit::checkbox(right, app.tr("prefs.studio_edges"), &mut edges).changed() {
                        app.ui.visual_style = if edges { 0 } else { 1 };
                    }
                }
            });
            ui_kit::settings_form(ui, t.space_24 * 6.0 + t.space_6, |ui| {
                ui_kit::row(ui, app.tr("prefs.studio_quality"), |ui| {
                    let all = crate::theme::StudioQuality::ALL;
                    let labels: Vec<&str> = all.iter().map(|q| crate::i18n::tr(q.label_id())).collect();
                    let mut selected = all.iter().position(|q| *q == app.preferences.studio_quality).unwrap_or(2);
                    let response = ui_kit::dropdown(ui, "studio_quality", &mut selected, &labels);
                    crate::scenario::publish_target("prefs:studio_quality", response.rect);
                    if let Some(q) = all.get(selected) {
                        app.preferences.studio_quality = *q;
                    }
                });
                ui_kit::row(ui, app.tr("prefs.studio_material"), |ui| {
                    ui.horizontal(|ui| {
                        let colour = crate::theme::parse_hex(&app.preferences.studio_material);
                        let (swatch, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
                        ui.painter().rect(
                            swatch,
                            t.radius_sm,
                            colour.unwrap_or(t.panel),
                            t.control_border_stroke(t.control_border),
                            egui::StrokeKind::Inside,
                        );
                        let id = egui::Id::new("sc_studio_material");
                        let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| app.preferences.studio_material.clone());
                        ui.set_max_width(96.0);
                        let (_, changed) = ui_kit::text_field(ui, &mut text, "#rrggbb");
                        if changed && let Some(c) = crate::theme::parse_hex(&text) {
                            app.preferences.studio_material = crate::theme::format_hex(c);
                        }
                        ui.data_mut(|d| d.insert_temp(id, text));
                    });
                });
            });
            setting::studio_metalness(app, ui);
            setting::studio_roughness(app, ui);
            ui_kit::text(ui, app.tr("prefs.studio_material_note"), ui_kit::Text::Hint("studio_material"));
        });
        let reset = ui_kit::button(ui, app.tr("prefs.studio_reset"), ui_kit::Button::Enabled(true));
        crate::scenario::publish_target("prefs:studio_reset", reset.rect);
        if reset.clicked() {
            reset_studio(app);
            ui.data_mut(|d| d.remove::<String>(egui::Id::new("sc_studio_material")));
            app.set_status(app.tr("prefs.studio_reset_done").to_string(), false);
        }
    });
}

/// Reset to Nuclear Graphite Studio: the preset as the view, with its own defaults (backdrop,
/// light, floor, default material, quality), shadows, contact shading and edges on. Designs and
/// the appearances assigned in them are not touched.
pub(crate) fn reset_studio(app: &mut SolveApp) {
    let d = Prefs::default();
    app.preferences.viewport_background = crate::theme::ViewportBackground::NuclearStudio;
    app.preferences.studio_gradient = d.studio_gradient;
    app.preferences.studio_light = d.studio_light;
    app.preferences.studio_ground = d.studio_ground;
    app.preferences.studio_material = d.studio_material;
    app.preferences.studio_metalness = d.studio_metalness;
    app.preferences.studio_roughness = d.studio_roughness;
    app.preferences.studio_quality = d.studio_quality;
    app.preferences.ambient_occlusion = true;
    app.ui.ground_shadow = true;
    if !matches!(app.ui.visual_style, 0 | 3) {
        app.ui.visual_style = 0;
    }
}
