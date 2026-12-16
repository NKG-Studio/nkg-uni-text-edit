use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Rect, Stroke, TextStyle, Ui,
    Visuals, epaint::Shadow,
};

pub const RADIUS: CornerRadius = CornerRadius::same(5);
pub const CONTROL_HEIGHT: f32 = 28.0;
pub const BACKGROUND: Color32 = Color32::from_rgb(23, 24, 29);
pub const PANEL: Color32 = Color32::from_rgba_unmultiplied_const(44, 48, 60, 178);
pub const BORDER: Color32 = Color32::from_rgba_premultiplied(38, 38, 38, 38);
pub const TEXT: Color32 = Color32::from_rgb(235, 237, 244);
pub const MUTED: Color32 = Color32::from_rgb(159, 163, 177);
pub const ACCENT: Color32 = Color32::from_rgb(255, 151, 95);
pub const INK: Color32 = Color32::from_rgb(37, 25, 21);
pub const HOVER: Color32 = Color32::from_rgb(63, 68, 82);
pub const THUMB_WIDTH: f32 = 5.0;
pub const THUMB_OPACITY: f32 = 0.38;
pub const THUMB_HOVER_OPACITY: f32 = 0.76;
pub const SELECTION: Color32 = Color32::from_rgb(83, 55, 45);
pub const TEXT_ON_SELECTION: Color32 = Color32::WHITE;
pub const MUTED_ON_SELECTION: Color32 = Color32::from_rgb(244, 201, 177);
pub const HIGHLIGHT: Color32 = Color32::from_rgb(90, 61, 24);
pub const SELECTED_LINE: Color32 = Color32::from_rgb(57, 43, 42);
pub const DIFF_REPLACE: Color32 = Color32::from_rgb(63, 57, 25);
pub const DIFF_DELETE: Color32 = Color32::from_rgb(64, 35, 35);
pub const DIFF_INSERT: Color32 = Color32::from_rgb(33, 58, 38);
pub const WARNING: Color32 = Color32::from_rgb(220, 180, 80);
pub const ERROR: Color32 = Color32::from_rgb(244, 135, 113);
pub const JSON_KEY: Color32 = Color32::from_rgb(156, 220, 254);
pub const JSON_STRING: Color32 = Color32::from_rgb(206, 145, 120);
pub const JSON_NUMBER: Color32 = Color32::from_rgb(181, 206, 168);
pub const JSON_LITERAL: Color32 = Color32::from_rgb(86, 156, 214);
pub const LOG_DEBUG: Color32 = Color32::from_rgb(142, 142, 142);

const SHADOW: Shadow = Shadow {
    offset: [0, 4],
    blur: 16,
    spread: 0,
    color: Color32::from_black_alpha(46),
};

pub fn card() -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(RADIUS)
        .inner_margin(Margin::symmetric(6, 4))
}

pub fn glass() -> Frame {
    card().outer_margin(3).shadow(SHADOW)
}

pub fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(label).color(INK).strong()).fill(ACCENT)
}

pub fn field<'a>(text: &'a mut String, hint: &'static str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(hint)
        .margin(Margin::symmetric(6, 6))
        .vertical_align(egui::Align::Center)
        .desired_width(f32::INFINITY)
}

pub fn position_slider(ui: &mut Ui, ratio: &mut f64) -> egui::Response {
    // Keep egui's focus, AccessKit, keyboard and drag behavior on the full 28-point target.
    // A zero-width native handle maps the entire rail to 0..=1, independently of hit height.
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 210.0).max(48.0);
            ui.set_opacity(0.0);
            ui.add(
                egui::Slider::new(ratio, 0.0..=1.0)
                    .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: 0.0 })
                    .show_value(false),
            )
        })
        .inner;
    if response.drag_started() {
        response.request_focus();
    }
    let rect = response.rect;
    let center = egui::pos2(egui::lerp(rect.x_range(), *ratio as f32), rect.center().y);
    let painter = ui.painter();
    painter.line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(4.0, HOVER),
    );
    painter.line_segment([rect.left_center(), center], Stroke::new(4.0, ACCENT));
    let active = response.hovered() || response.dragged() || response.has_focus();
    painter.circle_filled(center, if active { 6.0 } else { 5.0 }, ACCENT);
    response
}

pub fn progress(ratio: f32) -> egui::ProgressBar {
    egui::ProgressBar::new(ratio)
        .desired_height(6.0)
        .corner_radius(RADIUS)
        .fill(ACCENT)
}

// The editor panes tile, never overlap. Their only common backdrop is the static wash,
// so filter it once rather than reading the GL framebuffer on every scroll.
const UV: Rect = Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1.0, 1.0),
};

#[derive(Clone, Copy)]
pub struct Frost(egui::TextureId);

pub struct Backdrop {
    wash: egui::TextureHandle,
    blurred: egui::TextureHandle,
}

impl Backdrop {
    pub fn new(ctx: &egui::Context) -> Self {
        let wash = image::RgbImage::from_fn(192, 120, |x, y| {
            let u = x as f32 / 191.0;
            let v = y as f32 / 119.0;
            let center = 4.0 * (u - 0.5).abs().max((v - 0.5).abs()).powi(2);
            let channel = |tl, tr, bl, br, mid| {
                let top = egui::lerp(tl..=tr, u);
                let bottom = egui::lerp(bl..=br, u);
                egui::lerp(mid..=egui::lerp(top..=bottom, v), center) as u8
            };
            image::Rgb([
                channel(54.0, 29.0, 24.0, 30.0, 20.0),
                channel(49.0, 43.0, 34.0, 27.0, 22.0),
                channel(61.0, 58.0, 45.0, 36.0, 29.0),
            ])
        });
        let upload = |name, image: &image::RgbImage| {
            ctx.load_texture(
                name,
                egui::ColorImage::from_rgb(
                    [image.width() as usize, image.height() as usize],
                    image,
                ),
                egui::TextureOptions::LINEAR,
            )
        };
        Self {
            wash: upload("editor-wash", &wash),
            blurred: upload("editor-frost", &image::imageops::blur(&wash, 3.0)),
        }
    }

    pub fn paint(&self, ui: &Ui) -> Frost {
        ui.painter()
            .image(self.wash.id(), ui.ctx().content_rect(), UV, Color32::WHITE);
        Frost(self.blurred.id())
    }
}

impl Frost {
    pub fn panel(
        self,
        ui: &mut Ui,
        panel: egui::Panel,
        frame: Frame,
        contents: impl FnOnce(&mut Ui),
    ) {
        let underlay = ui.painter().add(egui::Shape::Noop);
        let response = panel
            .show_separator_line(false)
            .frame(frame)
            .show(ui, contents);
        let rect = response.response.rect - frame.outer_margin;
        let uv =
            egui::emath::RectTransform::from_to(ui.ctx().content_rect(), UV).transform_rect(rect);
        ui.painter().set(
            underlay,
            egui::epaint::RectShape::filled(rect, RADIUS, Color32::WHITE).with_texture(self.0, uv),
        );
    }
}

pub fn configure(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
    let mut visuals = Visuals::dark();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = Color32::from_rgb(44, 48, 60);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = RADIUS;
    visuals.menu_corner_radius = RADIUS;
    visuals.window_shadow = SHADOW;
    visuals.popup_shadow = SHADOW;
    visuals.extreme_bg_color = Color32::from_rgb(27, 30, 40);
    visuals.faint_bg_color = PANEL;
    visuals.code_bg_color = BACKGROUND;
    visuals.weak_text_color = Some(MUTED);
    visuals.hyperlink_color = ACCENT;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = ERROR;
    visuals.text_cursor.stroke.color = ACCENT;
    visuals.selection.bg_fill = SELECTION;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    let widgets = &mut visuals.widgets;
    let control = Color32::from_rgb(51, 55, 68);
    for (state, fill, stroke) in [
        (&mut widgets.noninteractive, PANEL, BORDER),
        (&mut widgets.inactive, control, BORDER),
        (&mut widgets.hovered, HOVER, MUTED),
        (&mut widgets.active, SELECTION, ACCENT),
        (&mut widgets.open, SELECTION, ACCENT),
    ] {
        state.corner_radius = RADIUS;
        state.expansion = 0.0;
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke.color = TEXT;
    }
    context.set_visuals_of(egui::Theme::Dark, visuals);
    context.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(6.0, 4.0);
        style.spacing.interact_size = egui::Vec2::splat(CONTROL_HEIGHT);
        style.spacing.indent = 14.0;
        style.spacing.scroll = egui::style::ScrollStyle {
            floating_width: THUMB_WIDTH,
            bar_width: 8.0,
            floating_allocated_width: 6.0,
            foreground_color: true,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.0,
            interact_background_opacity: 0.0,
            dormant_handle_opacity: THUMB_OPACITY,
            active_handle_opacity: 0.5,
            interact_handle_opacity: THUMB_HOVER_OPACITY,
            ..egui::style::ScrollStyle::floating()
        };
        style.spacing.icon_width = 17.0;
        style.spacing.icon_spacing = 4.0;
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        );
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(13.0, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        );
    });

    install_system_cjk_font(context);
}

fn install_system_cjk_font(context: &egui::Context) {
    let candidates = if cfg!(windows) {
        vec![
            std::path::PathBuf::from(r"C:\Windows\Fonts\msyh.ttc"),
            std::path::PathBuf::from(r"C:\Windows\Fonts\simhei.ttf"),
        ]
    } else if cfg!(target_os = "macos") {
        vec![std::path::PathBuf::from(
            "/System/Library/Fonts/PingFang.ttc",
        )]
    } else {
        vec![
            std::path::PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
            std::path::PathBuf::from("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc"),
        ]
    };

    let Some((path, bytes)) = candidates
        .into_iter()
        .find_map(|path| std::fs::read(&path).ok().map(|bytes| (path, bytes)))
    else {
        return;
    };

    let mut fonts = egui::FontDefinitions::default();
    let font_name = format!("nkg-cjk-{}", path.display());
    fonts
        .font_data
        .insert(font_name.clone(), egui::FontData::from_owned(bytes).into());
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push(font_name.clone());
    }
    context.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(color: Color32) -> f32 {
        fn linear(channel: u8) -> f32 {
            let channel = channel as f32 / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        }

        0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
    }

    fn contrast_ratio(left: Color32, right: Color32) -> f32 {
        let left = relative_luminance(left);
        let right = relative_luminance(right);
        let (lighter, darker) = if left >= right {
            (left, right)
        } else {
            (right, left)
        };
        (lighter + 0.05) / (darker + 0.05)
    }

    #[test]
    fn controls_and_selections_meet_normal_text_contrast() {
        for (foreground, background) in [
            (INK, ACCENT),
            (ACCENT, SELECTION),
            (MUTED, Color32::from_rgb(44, 48, 60)),
            (TEXT, BACKGROUND),
            (TEXT, HOVER),
            (TEXT, DIFF_DELETE),
            (TEXT, DIFF_INSERT),
            (TEXT, DIFF_REPLACE),
            (TEXT_ON_SELECTION, SELECTION),
            (TEXT_ON_SELECTION, SELECTED_LINE),
            (MUTED_ON_SELECTION, SELECTED_LINE),
        ] {
            assert!(contrast_ratio(foreground, background) >= 4.5);
        }
    }
}
