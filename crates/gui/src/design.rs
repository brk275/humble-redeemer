use super::*;
use egui::{Align, FontFamily, FontId, Pos2, Rect, Shape, Stroke, vec2};
pub const BASE: Color32 = rgb(18, 18, 21);
pub const PANEL: Color32 = rgb(28, 28, 33);
pub const LINE: Color32 = rgb(51, 51, 58);
pub const INK: Color32 = rgb(246, 245, 244);
pub const GREEN: Color32 = rgb(104, 218, 166);
const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
fn bold(n: f32) -> FontId {
    FontId::new(n, FontFamily::Name("display".into()))
}
pub fn title(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).font(bold(size)).color(INK)
}
pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let family = FontFamily::Proportional;
    let mut display = fonts.families[&family].clone();
    // Load only installed system fonts. Keep egui fallbacks for missing glyphs.
    let faces = if cfg!(target_os = "macos") {
        [
            ("/System/Library/Fonts/HelveticaNeue.ttc", 0),
            ("/System/Library/Fonts/HelveticaNeue.ttc", 1),
        ]
    } else if cfg!(windows) {
        [
            ("C:/Windows/Fonts/segoeui.ttf", 0),
            ("C:/Windows/Fonts/seguisb.ttf", 0),
        ]
    } else {
        [
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 0),
        ]
    };
    for (i, (path, index)) in faces.into_iter().enumerate() {
        if let Ok(data) = std::fs::read(path) {
            let name = format!("system-{i}");
            let mut face = egui::FontData::from_owned(data);
            face.index = index;
            fonts.font_data.insert(name.clone(), face.into());
            if i == 0 {
                fonts.families.get_mut(&family).unwrap().insert(0, name);
            } else {
                display.insert(0, name);
            }
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("display".into()), display);
    ctx.set_fonts(fonts);
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = BASE;
    v.window_fill = PANEL;
    v.extreme_bg_color = rgb(14, 14, 17);
    v.faint_bg_color = rgb(33, 33, 39);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = rgb(130, 61, 44);
    v.selection.stroke = Stroke::new(1_f32, INK);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1_f32, rgb(220, 219, 225));
    v.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, LINE);
    for (w, c, b) in [
        (&mut v.widgets.inactive, rgb(40, 40, 47), rgb(61, 61, 69)),
        (&mut v.widgets.hovered, rgb(56, 55, 64), rgb(100, 99, 109)),
        (&mut v.widgets.active, rgb(66, 62, 69), ACCENT),
        (&mut v.widgets.open, rgb(46, 45, 51), rgb(85, 85, 94)),
    ] {
        w.weak_bg_fill = c;
        w.bg_fill = c;
        w.bg_stroke = Stroke::new(1_f32, b);
        w.fg_stroke = Stroke::new(1.4_f32, INK);
        w.corner_radius = 7.into();
        w.expansion = 0.;
    }
    style.visuals = v;
    style.spacing.item_spacing = vec2(9., 7.);
    style.spacing.button_padding = vec2(12., 7.);
    style.spacing.interact_size.y = 30.;
    style.spacing.combo_height = 310.;
    for (t, f) in [
        (egui::TextStyle::Heading, bold(21.)),
        (egui::TextStyle::Body, FontId::proportional(14.)),
        (egui::TextStyle::Button, FontId::proportional(14.)),
        (egui::TextStyle::Small, FontId::proportional(12.5)),
    ] {
        style.text_styles.insert(t, f);
    }
    ctx.set_style(style);
}
fn icon(p: &egui::Painter, c: Pos2, page: Page, color: Color32) {
    let s = Stroke::new(1.55_f32, color);
    let path = |a: &[(f32, f32)]| {
        p.add(Shape::line(
            a.iter().map(|&(x, y)| c + vec2(x, y)).collect(),
            s,
        ));
    };
    let rect = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_min_size(c + vec2(x, y), vec2(w, h)),
            1.5,
            s,
            egui::StrokeKind::Middle,
        );
    };
    match page {
        Page::Overview => {
            for x in [-8., 2.] {
                for y in [-8., 2.] {
                    rect(x, y, 6., 6.);
                }
            }
        }
        Page::Library => {
            rect(-8., -7., 4., 14.);
            path(&[(0., -7.), (0., 7.)]);
            path(&[(4., -7.), (8., 7.)]);
        }
        Page::Choice => {
            rect(-8., -3., 16., 10.);
            rect(-9., -6., 18., 4.);
            path(&[(0., 7.), (0., -6.), (-3., -9.), (-6., -8.), (-5., -6.)]);
            path(&[(0., -6.), (3., -9.), (6., -8.), (5., -6.)]);
        }
        Page::Psn => {
            path(&[
                (-9., 5.),
                (-7., -4.),
                (-5., -6.),
                (5., -6.),
                (7., -4.),
                (9., 5.),
                (7., 7.),
                (3., 3.),
                (-3., 3.),
                (-7., 7.),
                (-9., 5.),
            ]);
            path(&[(-6., -1.), (-2., -1.)]);
            path(&[(-4., -3.), (-4., 1.)]);
            for x in [3., 5.] {
                p.circle_filled(c + vec2(x, 3. - x), 1., color);
            }
        }
        Page::Review => {
            rect(-7., -7., 14., 15.);
            path(&[(-4., 0.), (-1., 3.), (4., -3.)]);
        }
        Page::Queue => {
            for y in [-6., 0., 6.] {
                p.circle_filled(c + vec2(-7., y), 1.25, color);
                path(&[(-3., y), (8., y)]);
            }
        }
        Page::Results => {
            p.circle_stroke(c, 8., s);
            path(&[(0., -5.), (0., 0.), (4., 2.)]);
        }
        Page::Settings => {
            for (x, y) in [(-3., -5.), (4., 5.)] {
                path(&[(-8., y), (x - 2., y)]);
                path(&[(x + 2., y), (8., y)]);
                p.circle_stroke(c + vec2(x, y), 2.3, s);
            }
        }
    }
}
fn nav(ui: &mut egui::Ui, current: &mut Page, page: Page) {
    let on = *current == page;
    let r = ui.add_sized(
        [ui.available_width(), 39.],
        egui::Button::new(page.name()).frame(false),
    );
    if r.clicked() {
        *current = page;
    }
    let p = ui.painter();
    let b = r.rect;
    // Paint a left-aligned label while retaining the native button's accessibility name.
    p.rect_filled(
        b,
        8.,
        if on {
            rgb(62, 40, 35)
        } else if r.hovered() || r.has_focus() {
            PANEL
        } else {
            rgb(23, 23, 27)
        },
    );
    let color = if on {
        ACCENT
    } else if r.hovered() {
        INK
    } else {
        rgb(188, 187, 197)
    };
    icon(p, b.left_center() + vec2(22., 0.), page, color);
    p.text(
        b.left_center() + vec2(44., 0.),
        egui::Align2::LEFT_CENTER,
        page.name(),
        if on {
            bold(14.)
        } else {
            FontId::proportional(14.5)
        },
        color,
    );
}
pub fn sidebar(ctx: &egui::Context, page: &mut Page) {
    egui::SidePanel::left("navigation")
        .exact_width(213.)
        .resizable(false)
        .frame(egui::Frame::new().fill(rgb(23, 23, 27)).inner_margin(14.))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            let (b, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 62.), egui::Sense::hover());
            let p = ui.painter();
            let c = b.left_center() + vec2(24., 0.);
            p.rect_filled(Rect::from_center_size(c, vec2(34., 34.)), 10., ACCENT);
            key(p, c, 0.82, BASE);
            p.text(
                c + vec2(27., -9.),
                egui::Align2::LEFT_CENTER,
                "Humble",
                bold(16.),
                INK,
            );
            p.text(
                c + vec2(27., 9.),
                egui::Align2::LEFT_CENTER,
                "Redeemer",
                bold(16.),
                INK,
            );
            for (label, pages) in [
                (
                    "COLLECTION",
                    &[Page::Overview, Page::Library, Page::Choice, Page::Psn][..],
                ),
                ("ACTIVITY", &[Page::Review, Page::Queue, Page::Results][..]),
            ] {
                ui.add_space(23.);
                ui.horizontal(|ui| {
                    ui.add_space(12.);
                    ui.label(
                        RichText::new(label)
                            .font(bold(10.5))
                            .extra_letter_spacing(1.3)
                            .color(MUTED),
                    );
                });
                ui.add_space(5.);
                for page_id in pages {
                    nav(ui, page, *page_id);
                }
            }
            ui.with_layout(egui::Layout::bottom_up(Align::LEFT), |ui| {
                nav(ui, page, Page::Settings);
                ui.add_space(6.);
                ui.separator();
            });
        });
}
fn key(p: &egui::Painter, c: Pos2, k: f32, color: Color32) {
    let at = |x, y| c + vec2(x * k, y * k);
    let s = Stroke::new(3.5 * k, color);
    p.circle_stroke(at(5., -5.), 6., s);
    for ((x, y), (a, b)) in [
        ((1., -1.), (-11., 11.)),
        ((-9., 9.), (-6., 12.)),
        ((-5., 5.), (-2., 8.)),
    ] {
        p.line_segment([at(x, y), at(a, b)], s);
    }
}
fn artwork(p: &egui::Painter, b: Rect) {
    let p = p.with_clip_rect(b.shrink(1.));
    let center = b.right_center() - vec2(133., 0.);
    for i in 0..17 {
        p.circle_stroke(
            center,
            72. + i as f32 * 10.,
            Stroke::new(1_f32, Color32::from_white_alpha(13)),
        );
    }
    for (offset, angle, fill) in [
        (vec2(-38., 3.), -0.39, rgb(111, 61, 53)),
        (vec2(-15., 1.), -0.17, rgb(181, 82, 54)),
        (vec2(12., 0.), 0.14, ACCENT),
    ] {
        let rot = egui::emath::Rot2::from_angle(angle);
        let at = |x, y| center + offset + rot * vec2(x, y);
        let corners = [
            (-65., -42.),
            (65., -42.),
            (72., -35.),
            (72., 35.),
            (65., 42.),
            (-65., 42.),
            (-72., 35.),
            (-72., -35.),
        ];
        p.add(Shape::convex_polygon(
            corners.iter().map(|&(x, y)| at(x, y)).collect(),
            fill,
            Stroke::new(1.5_f32, BASE),
        ));
        if fill == ACCENT {
            key(&p, at(-18., 0.), 1.42, BASE);
            for i in 0..9 {
                let y = -37. + i as f32 * 9.;
                p.line_segment([at(34., y), at(34., y + 4.)], Stroke::new(1.4_f32, BASE));
            }
            for y in [-42., 42.] {
                p.circle_filled(at(34., y), 5., rgb(38, 31, 33));
            }
            for i in 0..15 {
                let y = -28. + i as f32 * 4.;
                p.line_segment(
                    [at(45., y), at(61., y)],
                    Stroke::new(if i % 3 == 0 { 2.6_f32 } else { 1. }, BASE),
                );
            }
        }
    }
}
pub fn hero(ui: &mut egui::Ui, headline: &str, detail: &str, action: &str) -> bool {
    let (b, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 164.), egui::Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Label,
            true,
            format!("{headline}. {detail}"),
        )
    });
    let p = ui.painter();
    p.rect_filled(b, 15., rgb(38, 31, 33));
    p.rect_stroke(
        b,
        15.,
        Stroke::new(1_f32, rgb(68, 47, 43)),
        egui::StrokeKind::Inside,
    );
    if b.width() > 675. {
        artwork(p, b);
    }
    let at = b.min + vec2(25., 22.);
    p.text(at, egui::Align2::LEFT_TOP, headline, bold(28.), INK);
    p.text(
        at + vec2(0., 43.),
        egui::Align2::LEFT_TOP,
        detail,
        FontId::proportional(14.),
        rgb(209, 192, 189),
    );
    ui.place(
        Rect::from_min_size(at + vec2(0., 82.), vec2(158., 36.)),
        egui::Button::new(title(action, 14.).color(BASE))
            .min_size(vec2(158., 36.))
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .corner_radius(8.),
    )
    .clicked()
}
pub fn section(ui: &mut egui::Ui, label: &str) {
    ui.add_space(14.);
    ui.label(title(label, 18.));
    ui.add_space(4.);
}
pub fn account(
    ui: &mut egui::Ui,
    name: &str,
    detail: &str,
    action: &str,
    connected: bool,
    enabled: bool,
) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.set_min_height(60.);
        let (r, _) = ui.allocate_exact_size(vec2(38., 38.), egui::Sense::hover());
        let p = ui.painter();
        let c = r.center();
        let color = match name {
            "Steam" => rgb(35, 74, 106),
            "PlayStation" => rgb(40, 73, 185),
            _ => rgb(183, 54, 60),
        };
        p.rect_filled(r, 11., color);
        if name == "PlayStation" {
            icon(p, c, Page::Psn, INK);
        } else if name == "Steam" {
            let a = c + vec2(5., -5.);
            let b = c + vec2(-5., 6.);
            p.circle_stroke(a, 6., Stroke::new(2_f32, INK));
            p.circle_filled(a, 3., INK);
            p.circle_stroke(b, 4., Stroke::new(2_f32, INK));
            p.line_segment([b, a], Stroke::new(4_f32, INK));
            p.line_segment([b, c + vec2(-16., 1.)], Stroke::new(3_f32, INK));
        } else {
            p.text(c, egui::Align2::CENTER_CENTER, "H", bold(22.), INK);
        }
        ui.add_space(5.);
        ui.allocate_ui_with_layout(
            vec2((ui.available_width() - 145.).max(175.), 42.),
            egui::Layout::top_down(Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.y = 3.;
                ui.label(title(name, 15.));
                ui.add(
                    egui::Label::new(RichText::new(detail).size(13.).color(if connected {
                        GREEN
                    } else {
                        MUTED
                    }))
                    .truncate(),
                )
                .on_hover_text(detail);
            },
        );
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            if connected {
                ui.colored_label(GREEN, "Connected");
            } else {
                clicked = ui
                    .add_enabled(enabled, egui::Button::new(action).min_size(vec2(108., 32.)))
                    .clicked();
            }
        });
    });
    clicked
}
