//! Text input wrapper whose insertion caret eases between positions.
//!
//! Egui paints a hard-snapping caret. Every text field in Nyx routes through this wrapper so
//! arrow keys, clicks and typing glide the caret over ~85 ms, matching the composer's custom
//! caret. Egui's native caret is hidden only while the wrapped widget paints; the wrapper keeps
//! IME composition, selection and scrolling behaviour from `TextEdit`.
use eframe::egui::{
    self, Color32, CornerRadius, Frame, Galley, Id, IntoAtoms, Margin, Pos2, Rect, Response, Stroke, Ui, Vec2,
    Widget,
};
use std::sync::Arc;

#[derive(Clone, Copy, Default)]
struct CaretAnim {
    from: Pos2,
    to: Pos2,
    start: f64,
    height: f32,
    init: bool,
}

impl CaretAnim {
    const DURATION: f64 = 0.085;

    fn pos(&self, now: f64) -> Pos2 {
        let t = ((now - self.start) / Self::DURATION).clamp(0.0, 1.0) as f32;
        let eased = 1.0 - (1.0 - t).powi(3);
        self.from + (self.to - self.from) * eased
    }

    fn settling(&self, now: f64) -> bool {
        self.init && (now - self.start) < Self::DURATION
    }
}

pub struct SmoothTextEdit<'t> {
    inner: egui::TextEdit<'t>,
}

impl<'t> SmoothTextEdit<'t> {
    pub fn singleline(text: &'t mut dyn egui::TextBuffer) -> Self {
        Self { inner: egui::TextEdit::singleline(text) }
    }

    pub fn multiline(text: &'t mut dyn egui::TextBuffer) -> Self {
        Self { inner: egui::TextEdit::multiline(text) }
    }

    pub fn code_editor(mut self) -> Self {
        self.inner = self.inner.code_editor();
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.inner = self.inner.id(id);
        self
    }

    pub fn id_salt(mut self, id_salt: impl egui::AsIdSalt) -> Self {
        self.inner = self.inner.id_salt(id_salt);
        self
    }

    pub fn hint_text(mut self, hint_text: impl IntoAtoms<'static>) -> Self {
        self.inner = self.inner.hint_text(hint_text);
        self
    }

    pub fn password(mut self, password: bool) -> Self {
        self.inner = self.inner.password(password);
        self
    }

    pub fn font(mut self, font_selection: impl Into<egui::FontSelection>) -> Self {
        self.inner = self.inner.font(font_selection);
        self
    }

    pub fn text_color(mut self, text_color: Color32) -> Self {
        self.inner = self.inner.text_color(text_color);
        self
    }

    pub fn layouter(
        mut self,
        layouter: &'t mut dyn FnMut(&Ui, &dyn egui::TextBuffer, f32) -> Arc<Galley>,
    ) -> Self {
        self.inner = self.inner.layouter(layouter);
        self
    }

    pub fn interactive(mut self, interactive: bool) -> Self {
        self.inner = self.inner.interactive(interactive);
        self
    }

    pub fn frame(mut self, frame: Frame) -> Self {
        self.inner = self.inner.frame(frame);
        self
    }

    pub fn margin(mut self, margin: impl Into<Margin>) -> Self {
        self.inner = self.inner.margin(margin);
        self
    }

    pub fn desired_width(mut self, desired_width: f32) -> Self {
        self.inner = self.inner.desired_width(desired_width);
        self
    }

    pub fn desired_rows(mut self, desired_height_rows: usize) -> Self {
        self.inner = self.inner.desired_rows(desired_height_rows);
        self
    }

    pub fn show(self, ui: &mut Ui) -> egui::text_edit::TextEditOutput {
        let style = ui.visuals().text_cursor;
        let color = style.stroke.color;
        ui.visuals_mut().text_cursor.stroke = Stroke::NONE;
        ui.visuals_mut().text_cursor.blink = false;
        ui.visuals_mut().text_cursor.preview = false;
        let output = self.inner.show(ui);
        ui.visuals_mut().text_cursor = style;
        paint_caret(ui, &output, color);
        output
    }
}

impl Widget for SmoothTextEdit<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        self.show(ui).response.response
    }
}

fn paint_caret(ui: &mut Ui, output: &egui::text_edit::TextEditOutput, color: Color32) {
    let id = output.response.id.with("nyx-smooth-caret");
    let ctx = ui.ctx().clone();
    let focused = output.response.has_focus();
    if !focused {
        ctx.data_mut(|d| {
            if let Some(mut anim) = d.get_temp::<CaretAnim>(id) {
                anim.init = false;
                d.insert_temp(id, anim);
            }
        });
        return;
    }
    let Some(range) = output.cursor_range else { return };
    let caret = output.galley.pos_from_cursor(range.primary);
    let target = Pos2::new(output.galley_pos.x + caret.left(), output.galley_pos.y + caret.top());
    let height = caret.height().max(18.0);
    let now = ui.input(|i| i.time);
    let mut anim = ctx.data_mut(|d| d.get_temp::<CaretAnim>(id).unwrap_or_default());
    let far = anim.to.distance(target) > 220.0;
    if !anim.init || far {
        anim.from = target;
        anim.to = target;
        anim.start = now;
        anim.height = height;
        anim.init = true;
    } else if anim.to.distance(target) > 0.35 || (anim.height - height).abs() > 0.5 {
        anim.from = anim.pos(now);
        anim.to = target;
        anim.start = now;
        anim.height = height;
    }
    let pos = anim.pos(now);
    let clip = output.text_clip_rect.expand(2.0).intersect(ui.clip_rect());
    let painter = ui.painter().with_clip_rect(clip);
    let glow = Rect::from_min_size(pos, Vec2::new(3.0, height));
    painter.rect_filled(glow, CornerRadius::same(2), crate::theme::alpha(color, 56));
    let bar = Rect::from_min_size(pos + Vec2::new(0.5, 1.0), Vec2::new(2.0, (height - 2.0).max(4.0)));
    painter.rect_filled(bar, CornerRadius::same(1), color);
    if anim.settling(now) {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(id, anim));
}
