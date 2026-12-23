use embedded_graphics_core::{
    geometry::{Point, Size},
    primitives::Rectangle,
};

pub const DESIGN_WIDTH: u16 = 320;
pub const DESIGN_HEIGHT: u16 = 170;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontMetrics {
    pub char_width: u16,
    pub line_height: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Region {
    pub const fn right(self) -> u16 {
        self.x.saturating_add(self.width)
    }

    pub const fn bottom(self) -> u16 {
        self.y.saturating_add(self.height)
    }

    pub const fn inset(self, amount: u16) -> Self {
        let twice = amount.saturating_mul(2);
        Self {
            x: self.x.saturating_add(amount),
            y: self.y.saturating_add(amount),
            width: self.width.saturating_sub(twice),
            height: self.height.saturating_sub(twice),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    width: u16,
    height: u16,
    font: FontMetrics,
    header: Region,
    body: Region,
    footer: Region,
}

impl Layout {
    pub const fn new(width: u16, height: u16, font: FontMetrics) -> Self {
        let width = if width == 0 { 1 } else { width };
        let height = if height == 0 { 1 } else { height };
        let scaled_header = scale_u16(24, height, DESIGN_HEIGHT);
        let header_height = if scaled_header == 0 {
            1
        } else if scaled_header > height {
            height
        } else {
            scaled_header
        };
        let scaled_footer_y = scale_u16(146, height, DESIGN_HEIGHT);
        let footer_y = if scaled_footer_y < header_height {
            header_height
        } else if scaled_footer_y > height {
            height
        } else {
            scaled_footer_y
        };
        let body_height = footer_y.saturating_sub(header_height);
        let footer_height = height.saturating_sub(footer_y);
        Self {
            width,
            height,
            font,
            header: Region {
                x: 0,
                y: 0,
                width,
                height: header_height,
            },
            body: Region {
                x: 0,
                y: header_height,
                width,
                height: body_height,
            },
            footer: Region {
                x: 0,
                y: footer_y,
                width,
                height: footer_height,
            },
        }
    }

    #[cfg(target_arch = "xtensa")]
    pub fn active() -> Self {
        use crate::boards::api::DisplaySpec;
        use embedded_graphics::mono_font::ascii::{FONT_4X6, FONT_6X10, FONT_8X13};
        type Spec = crate::boards::board::ActiveDisplaySpec;
        let font = if Spec::WIDTH < 280 || Spec::HEIGHT < 150 {
            &FONT_4X6
        } else if Spec::WIDTH >= 400 || Spec::HEIGHT >= 240 {
            &FONT_8X13
        } else {
            &FONT_6X10
        };
        Self::new(
            Spec::WIDTH,
            Spec::HEIGHT,
            FontMetrics {
                char_width: font.character_size.width as u16,
                line_height: font.character_size.height as u16,
            },
        )
    }

    pub const fn height(self) -> u16 {
        self.height
    }

    pub const fn safe_bounds(self) -> Region {
        Region {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    pub const fn font(self) -> FontMetrics {
        self.font
    }

    pub const fn header(self) -> Region {
        self.header
    }

    pub const fn body(self) -> Region {
        self.body
    }

    pub const fn footer(self) -> Region {
        self.footer
    }

    pub const fn x(self, design_x: i32) -> i32 {
        scale_i32(design_x, self.width, DESIGN_WIDTH)
    }

    pub const fn y(self, design_y: i32) -> i32 {
        scale_i32(design_y, self.height, DESIGN_HEIGHT)
    }

    pub const fn panel_width(self, left_margin: u16, right_margin: u16) -> u32 {
        (DESIGN_WIDTH as u32)
            .saturating_sub(left_margin as u32)
            .saturating_sub(right_margin as u32)
    }

    pub const fn panel_size(self, left_margin: u16, right_margin: u16, design_height: u32) -> Size {
        self.size(self.panel_width(left_margin, right_margin), design_height)
    }

    pub fn point(self, x: i32, y: i32) -> Point {
        self.physical_point(self.x(x), self.y(y))
    }

    pub fn header_point(self, design_x: i32) -> Point {
        let header = self.header();
        let y = header.y as i32 + scale_u16(14, self.height, DESIGN_HEIGHT) as i32;
        self.physical_point(self.x(design_x), y)
    }

    pub fn footer_point(self, design_x: i32, design_offset: u16) -> Point {
        let footer = self.footer();
        let y = footer.y as i32 + scale_u16(design_offset, self.height, DESIGN_HEIGHT) as i32;
        self.physical_point(self.x(design_x), y)
    }

    pub fn clipped_rect(self, x: i32, y: i32, width: u32, height: u32) -> Rectangle {
        let left = x.clamp(0, DESIGN_WIDTH as i32);
        let top = y.clamp(0, DESIGN_HEIGHT as i32);
        let right = (x.max(0) as u32)
            .saturating_add(width)
            .min(DESIGN_WIDTH as u32)
            .max(left as u32);
        let bottom = (y.max(0) as u32)
            .saturating_add(height)
            .min(DESIGN_HEIGHT as u32)
            .max(top as u32);
        Rectangle::new(
            self.point(left, top),
            self.size(right - left as u32, bottom - top as u32),
        )
    }

    pub const fn row_height(self, design_padding: u16) -> u16 {
        let numerator = self.font.line_height as u32 * DESIGN_HEIGHT as u32;
        let font_height = numerator.div_ceil(self.height as u32) as u16;
        font_height.saturating_add(design_padding)
    }

    fn physical_point(self, x: i32, y: i32) -> Point {
        let bounds = self.safe_bounds();
        Point::new(
            x.clamp(bounds.x as i32, bounds.right().saturating_sub(1) as i32),
            y.clamp(bounds.y as i32, bounds.bottom().saturating_sub(1) as i32),
        )
    }

    pub const fn size(self, width: u32, height: u32) -> Size {
        Size::new(
            scale_u32(width, self.width, DESIGN_WIDTH),
            scale_u32(height, self.height, DESIGN_HEIGHT),
        )
    }

    pub fn visible_rows(
        self,
        design_start_y: i32,
        design_step: u16,
        design_row_height: u16,
        reserve_footer: bool,
    ) -> usize {
        let start = scale_i32(design_start_y, self.height, DESIGN_HEIGHT).max(0);
        let step = scale_u16(design_step, self.height, DESIGN_HEIGHT).max(1) as i32;
        let padding = design_row_height.saturating_sub(10);
        let row_height = scale_u16(self.row_height(padding), self.height, DESIGN_HEIGHT) as i32;
        let bottom = if reserve_footer {
            self.footer.y as i32
        } else {
            self.height as i32
        };
        let available = bottom.saturating_sub(start).saturating_sub(row_height);
        if available < 0 {
            1
        } else {
            (available / step + 1) as usize
        }
    }

    pub fn text_columns(self, region: Region) -> usize {
        (region.right().saturating_sub(region.x) / self.font.char_width.max(1)) as usize
    }
}

const fn scale_u16(value: u16, target: u16, design: u16) -> u16 {
    ((value as u32 * target as u32) / design as u32) as u16
}

const fn scale_u32(value: u32, target: u16, design: u16) -> u32 {
    value * target as u32 / design as u32
}

const fn scale_i32(value: i32, target: u16, design: u16) -> i32 {
    (value as i64 * target as i64 / design as i64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONT: FontMetrics = FontMetrics {
        char_width: 6,
        line_height: 10,
    };

    #[test]
    fn native_layout_preserves_reference_geometry() {
        let layout = Layout::new(320, 170, FONT);
        assert_eq!(
            layout.safe_bounds(),
            Region {
                x: 0,
                y: 0,
                width: 320,
                height: 170
            }
        );
        assert_eq!(layout.point(319, 169), Point::new(319, 169));
        assert_eq!(layout.size(304, 22), Size::new(304, 22));
        assert_eq!(layout.header().height, 24);
        assert_eq!(layout.footer().y, 146);
        assert_eq!(layout.header_point(6), Point::new(6, 14));
        assert_eq!(layout.footer_point(10, 6), Point::new(10, 152));
        assert_eq!(layout.row_height(8), 18);
        assert_eq!(layout.row_height(12), 22);
        let clipped = layout.clipped_rect(300, 160, 50, 30);
        assert_eq!(clipped.top_left, Point::new(300, 160));
        assert_eq!(clipped.size, Size::new(20, 10));
        assert_eq!(layout.visible_rows(28, 26, 22, false), 5);
        assert_eq!(layout.visible_rows(54, 22, 18, true), 4);
        assert_eq!(layout.text_columns(layout.body().inset(16)), 48);
    }

    #[test]
    fn scaled_geometry_stays_inside_display_bounds() {
        let layout = Layout::new(160, 80, FONT);
        assert_eq!(layout.point(319, 169), Point::new(159, 79));
        assert_eq!(layout.size(304, 22), Size::new(152, 10));
        assert!(layout.body().bottom() <= layout.height());
        assert!(layout.footer().right() <= 160);
        assert!(layout.visible_rows(54, 22, 18, true) >= 1);
    }
}
