//! Direct2D and DirectWrite behind a few drawing calls. Coordinates are pixels at 100 % scaling.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_ALPHA_MODE_UNKNOWN, D2D1_COLOR_F,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory,
    ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{BOOL, PCWSTR, Result, w};
use windows_numerics::Vector2;

use super::layout::Rect;
use super::theme::Rgb;
use crate::win::icon::Image;

#[derive(Clone, Copy)]
pub enum TextStyle {
    /// 20, semibold
    Title,
    /// 14
    Body,
    /// 14, semibold
    BodyStrong,
    /// 13
    Detail,
    /// 13, semibold
    DetailStrong,
    /// 12
    Caption,
    /// 12, goes on in the next line and starts at the top
    Label,
    Icon16,
    Icon12,
    Icon10,
    Icon8,
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Factories and text formats, shared by all windows. Replaced when the main window is hidden, not more
/// often: making them takes time and never gives everything back.
pub struct Fonts {
    d2d: ID2D1Factory,
    write: IDWriteFactory,
    /// In the order of `TextStyle`.
    formats: Vec<IDWriteTextFormat>,
    icons: PCWSTR,
    /// The one for icons of any size that was used last, and that size.
    sized: RefCell<Option<(u32, IDWriteTextFormat)>>,
}

impl Fonts {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let icons = if installed(&write, w!("Segoe Fluent Icons"))? {
                w!("Segoe Fluent Icons")
            } else {
                w!("Segoe MDL2 Assets")
            };
            let (ui, normal, strong) =
                (w!("Segoe UI"), DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            let formats = [
                (ui, strong, 20.0),
                (ui, normal, 14.0),
                (ui, strong, 14.0),
                (ui, normal, 13.0),
                (ui, strong, 13.0),
                (ui, normal, 12.0),
                (ui, normal, 12.0),
                (icons, normal, 16.0),
                (icons, normal, 12.0),
                (icons, normal, 10.0),
                (icons, normal, 8.0),
            ]
            .into_iter()
            .map(|(family, weight, size)| text_format(&write, family, weight, size))
            .collect::<Result<Vec<_>>>()?;
            // one baseline for every line: those with Chinese in them would otherwise sit a pixel higher
            for (format, size) in formats.iter().zip([20.0, 14.0, 14.0, 13.0, 13.0, 12.0, 12.0]) {
                format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 1.33 * size, 1.05 * size)?;
            }
            let label = &formats[TextStyle::Label as usize];
            label.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            label.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            Ok(Self { d2d, write, formats, icons, sized: RefCell::default() })
        }
    }

    fn icon_format(&self, size: u32) -> Result<IDWriteTextFormat> {
        let mut sized = self.sized.borrow_mut();
        if let Some((_, format)) = sized.as_ref().filter(|(known, _)| *known == size) {
            return Ok(format.clone());
        }
        let format = unsafe { text_format(&self.write, self.icons, DWRITE_FONT_WEIGHT_NORMAL, size as f32)? };
        *sized = Some((size, format.clone()));
        Ok(format)
    }

    pub fn width(&self, style: TextStyle, text: &str) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            let layout = self.write.CreateTextLayout(&wide, &self.formats[style as usize], 10_000.0, 100.0);
            let _ = layout.and_then(|layout| layout.GetMetrics(&mut metrics));
        }
        metrics.width.ceil()
    }
}

unsafe fn installed(write: &IDWriteFactory, family: PCWSTR) -> Result<bool> {
    let mut fonts: Option<IDWriteFontCollection> = None;
    let (mut index, mut exists) = (0, BOOL(0));
    unsafe {
        write.GetSystemFontCollection(&mut fonts, false)?;
        if let Some(fonts) = fonts {
            fonts.FindFamilyName(family, &mut index, &mut exists)?;
        }
    }
    Ok(exists.as_bool())
}

unsafe fn text_format(
    write: &IDWriteFactory,
    family: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let format = write.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let ellipsis = write.CreateEllipsisTrimmingSign(&format)?;
        let trimming =
            DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
        format.SetTrimming(&trimming, &ellipsis)?;
        Ok(format)
    }
}

/// The drawing surface of one window. Dropped while the window is hidden.
pub struct Canvas {
    fonts: Rc<Fonts>,
    target: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    scale: f32,
}

impl Canvas {
    pub fn new(fonts: &Rc<Fonts>, hwnd: HWND, scale: f32) -> Result<Self> {
        // software rendering: a GPU device costs far more memory than this window is worth
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_UNKNOWN,
                alphaMode: D2D1_ALPHA_MODE_UNKNOWN,
            },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            ..Default::default()
        };
        let window = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: client_size(hwnd)?,
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        unsafe {
            let target = fonts.d2d.CreateHwndRenderTarget(&properties, &window)?;
            let brush = target.CreateSolidColorBrush(&color(Rgb(0)), None)?;
            Ok(Self { fonts: fonts.clone(), target, brush, scale })
        }
    }

    pub fn resize(&mut self, hwnd: HWND, scale: f32) -> Result<()> {
        self.scale = scale;
        unsafe {
            self.target.SetDpi(96.0 * scale, 96.0 * scale);
            self.target.Resize(&client_size(hwnd)?)
        }
    }

    /// Width and height of the window.
    pub fn size(&self) -> (f32, f32) {
        let size = unsafe { self.target.GetSize() };
        (size.width, size.height)
    }

    pub fn paint(&self, background: Rgb, draw: impl FnOnce(&Self)) -> Result<()> {
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&color(background)));
            draw(self);
            self.target.EndDraw(None, None)
        }
    }

    pub fn width(&self, style: TextStyle, text: &str) -> f32 {
        self.fonts.width(style, text)
    }

    pub fn fonts(&self) -> &Fonts {
        &self.fonts
    }

    /// Nothing `draw` does shows outside `area`.
    pub fn clip(&self, area: Rect, draw: impl FnOnce()) {
        unsafe {
            self.target.PushAxisAlignedClip(&self.snap(area), D2D1_ANTIALIAS_MODE_ALIASED);
            draw();
            self.target.PopAxisAlignedClip();
        }
    }

    pub fn fill(&self, rect: Rect, radius: f32, rgb: Rgb) {
        let shape = D2D1_ROUNDED_RECT { rect: self.snap(rect), radiusX: radius, radiusY: radius };
        unsafe {
            self.brush.SetColor(&color(rgb));
            self.target.FillRoundedRectangle(&shape, &self.brush);
        }
    }

    /// A border one physical pixel wide, inside `rect`.
    pub fn outline(&self, rect: Rect, radius: f32, rgb: Rgb) {
        let pixel = 1.0 / self.scale;
        let mut inner = self.snap(rect);
        inner.left += pixel / 2.0;
        inner.top += pixel / 2.0;
        inner.right -= pixel / 2.0;
        inner.bottom -= pixel / 2.0;
        let shape = D2D1_ROUNDED_RECT { rect: inner, radiusX: radius, radiusY: radius };
        unsafe {
            self.brush.SetColor(&color(rgb));
            self.target.DrawRoundedRectangle(&shape, &self.brush, pixel, None);
        }
    }

    /// A horizontal line one physical pixel high.
    pub fn line(&self, x: f32, y: f32, width: f32, rgb: Rgb) {
        self.fill(Rect::new(x, y, width, 1.0 / self.scale), 0.0, rgb);
    }

    /// One line of text, vertically centred and cut off with "…" when it does not fit. Only a `Label` can
    /// have more lines.
    pub fn text(&self, style: TextStyle, text: &str, rect: Rect, align: Align, rgb: Rgb) {
        self.write(&self.fonts.formats[style as usize], text, rect, align, rgb);
    }

    /// The same with parts of it, given by their bytes, in another colour and semibold.
    pub fn marked_text(
        &self,
        style: TextStyle,
        text: &str,
        marks: &[Range<usize>],
        rect: Rect,
        [rgb, marked]: [Rgb; 2],
    ) {
        let format = &self.fonts.formats[style as usize];
        let units =
            |end: usize| text.get(..end.min(text.len())).map_or(0, |part| part.encode_utf16().count()) as u32;
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let made = self.fonts.write.CreateTextLayout(&wide, format, rect.w.max(0.0), rect.h);
            let brush = self.target.CreateSolidColorBrush(&color(marked), None);
            let (Ok(layout), Ok(brush)) = (made, brush) else { return };
            for mark in marks {
                let (start, end) = (units(mark.start), units(mark.end));
                let range = DWRITE_TEXT_RANGE { startPosition: start, length: end.saturating_sub(start) };
                let _ = layout.SetDrawingEffect(&brush, range);
                let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range);
            }
            self.brush.SetColor(&color(rgb));
            let options = D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
            self.target.DrawTextLayout(Vector2 { x: rect.x, y: rect.y }, &layout, &self.brush, options);
        }
    }

    fn write(&self, format: &IDWriteTextFormat, text: &str, rect: Rect, align: Align, rgb: Rgb) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let alignment: DWRITE_TEXT_ALIGNMENT = match align {
            Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        unsafe {
            let _ = format.SetTextAlignment(alignment);
            self.brush.SetColor(&color(rgb));
            self.target.DrawText(
                &wide,
                format,
                &D2D_RECT_F { left: rect.x, top: rect.y, right: rect.right(), bottom: rect.bottom() },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn icon(&self, style: TextStyle, glyph: &str, rect: Rect, rgb: Rgb) {
        self.text(style, glyph, rect, Align::Center, rgb);
    }

    pub fn sized_icon(&self, size: u32, glyph: &str, rect: Rect, rgb: Rgb) {
        if let Ok(format) = self.fonts.icon_format(size) {
            self.write(&format, glyph, rect, Align::Center, rgb);
        }
    }

    pub fn image(&self, image: &Image, rect: Rect) {
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U { width: image.width, height: image.height };
        let data = image.pixels.as_ptr().cast();
        unsafe {
            if let Ok(bitmap) = self.target.CreateBitmap(size, Some(data), image.width * 4, &properties) {
                let place = self.snap(rect);
                let smooth = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
                self.target.DrawBitmap(&bitmap, Some(&place), 1.0, smooth, None);
            }
        }
    }

    /// Edges on whole physical pixels, so that they stay sharp at 125 % and 150 %.
    fn snap(&self, rect: Rect) -> D2D_RECT_F {
        let px = |v: f32| (v * self.scale).round() / self.scale;
        D2D_RECT_F { left: px(rect.x), top: px(rect.y), right: px(rect.right()), bottom: px(rect.bottom()) }
    }
}

fn client_size(hwnd: HWND) -> Result<D2D_SIZE_U> {
    let mut client = RECT::default();
    unsafe { GetClientRect(hwnd, &mut client)? };
    Ok(D2D_SIZE_U { width: client.right as u32, height: client.bottom as u32 })
}

fn color(Rgb(rgb): Rgb) -> D2D1_COLOR_F {
    let part = |shift: u32| (rgb >> shift & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: part(16), g: part(8), b: part(0), a: 1.0 }
}
