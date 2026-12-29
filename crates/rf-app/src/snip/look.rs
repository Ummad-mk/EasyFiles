//! Lightweight dark/light color helper for the snip toolbar and notice windows.

use gpui::Hsla;

#[derive(Clone, Copy)]
pub(crate) struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub(crate) fn hsla(self) -> Hsla {
        gpui::Rgba { r: self.r, g: self.g, b: self.b, a: self.a }.into()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub mix: f32,
}

impl Palette {
    pub(crate) fn text(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 0.08, g: 0.08, b: 0.09, a: 0.96 } } else { Rgba { r: 0.96, g: 0.96, b: 0.97, a: 0.96 } }
    }
    pub(crate) fn text_dim(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 0.25, g: 0.25, b: 0.28, a: 0.80 } } else { Rgba { r: 0.80, g: 0.80, b: 0.84, a: 0.78 } }
    }
    pub(crate) fn text_faint(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 0.35, g: 0.35, b: 0.38, a: 0.65 } } else { Rgba { r: 0.68, g: 0.68, b: 0.72, a: 0.65 } }
    }
    pub(crate) fn hover_fill(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.07 } } else { Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.10 } }
    }
    pub(crate) fn pressed_fill(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.12 } } else { Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.16 } }
    }
    pub(crate) fn separator(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.14 } } else { Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.16 } }
    }
    pub(crate) fn card_bg(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.60 } } else { Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.07 } }
    }
    pub(crate) fn text_secondary(self) -> Rgba {
        self.text_dim()
    }
    pub(crate) fn field_fill(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.05 } } else { Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.08 } }
    }
    pub(crate) fn card_border(self) -> Rgba {
        if self.mix > 0.5 { Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.10 } } else { Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.12 } }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub pal: Palette,
    pub accent: Hsla,
    pub on_accent: Hsla,
}

impl Look {
    pub(crate) fn of(pal: Palette) -> Self {
        let accent: Hsla = gpui::rgb(0x10b981).into();
        let on_accent: Hsla = gpui::rgb(0xffffff).into();
        Self { pal, accent, on_accent }
    }
}
