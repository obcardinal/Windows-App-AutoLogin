use eframe::egui;
use std::sync::Arc;

pub const SEMIBOLD: &str = "Inter Semibold";

pub fn definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let inter = egui::FontData::from_static(include_bytes!("../assets/fonts/InterVariable.ttf"));
    let fallback = fonts.families[&egui::FontFamily::Proportional].clone();
    for (name, weight, family) in [
        ("Inter", 430.0, egui::FontFamily::Proportional),
        (SEMIBOLD, 620.0, egui::FontFamily::Name(SEMIBOLD.into())),
    ] {
        let face = inter.clone().tweak(egui::FontTweak {
            hinting_override: Some(true),
            coords: egui::epaint::text::VariationCoords::new([(b"wght", weight)]),
            ..Default::default()
        });
        fonts.font_data.insert(name.into(), Arc::new(face));
        let mut faces = fallback.clone();
        faces.insert(0, name.into());
        fonts.families.insert(family, faces);
    }

    fonts
}
