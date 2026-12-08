//! Style definitions for UI elements

use crate::core::color::Color;
use crate::core::geometry::Edges;
use bytemuck::{Pod, Zeroable};

/// Corner radii for rounded rectangles
#[derive(Debug, Clone, Copy, PartialEq, Default, Pod, Zeroable)]
#[repr(C)]
pub struct Corners {
    pub top_left: f32,
    pub top_right: f32,
    pub bottom_right: f32,
    pub bottom_left: f32,
}

impl Corners {
    pub const ZERO: Self = Self {
        top_left: 0.0,
        top_right: 0.0,
        bottom_right: 0.0,
        bottom_left: 0.0,
    };

    pub const fn new(top_left: f32, top_right: f32, bottom_right: f32, bottom_left: f32) -> Self {
        Self {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    pub const fn all(radius: f32) -> Self {
        Self::new(radius, radius, radius, radius)
    }

    pub const fn top(radius: f32) -> Self {
        Self::new(radius, radius, 0.0, 0.0)
    }

    pub const fn bottom(radius: f32) -> Self {
        Self::new(0.0, 0.0, radius, radius)
    }

    pub const fn left(radius: f32) -> Self {
        Self::new(radius, 0.0, 0.0, radius)
    }

    pub const fn right(radius: f32) -> Self {
        Self::new(0.0, radius, radius, 0.0)
    }

    pub fn max(&self) -> f32 {
        self.top_left
            .max(self.top_right)
            .max(self.bottom_right)
            .max(self.bottom_left)
    }

    pub fn is_zero(&self) -> bool {
        self.top_left == 0.0
            && self.top_right == 0.0
            && self.bottom_right == 0.0
            && self.bottom_left == 0.0
    }
}

impl From<f32> for Corners {
    fn from(radius: f32) -> Self {
        Self::all(radius)
    }
}

/// Border style for elements
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BorderStyle {
    pub width: Edges,
    pub color: Color,
    pub radius: Corners,
}

impl BorderStyle {
    pub const NONE: Self = Self {
        width: Edges::ZERO,
        color: Color::TRANSPARENT,
        radius: Corners::ZERO,
    };

    pub fn new(width: f32, color: Color) -> Self {
        Self {
            width: Edges::all(width),
            color,
            radius: Corners::ZERO,
        }
    }

    pub fn with_radius(mut self, radius: impl Into<Corners>) -> Self {
        self.radius = radius.into();
        self
    }
}

/// Background fill for elements
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Background {
    #[default]
    None,
    Solid(Color),
    LinearGradient {
        start: Color,
        end: Color,
        angle: f32, // degrees
    },
    RadialGradient {
        inner: Color,
        outer: Color,
    },
}

impl Background {
    pub const NONE: Self = Self::None;

    pub fn solid(color: impl Into<Color>) -> Self {
        Self::Solid(color.into())
    }

    pub fn linear_gradient(start: impl Into<Color>, end: impl Into<Color>, angle: f32) -> Self {
        Self::LinearGradient {
            start: start.into(),
            end: end.into(),
            angle,
        }
    }

    pub fn radial_gradient(inner: impl Into<Color>, outer: impl Into<Color>) -> Self {
        Self::RadialGradient {
            inner: inner.into(),
            outer: outer.into(),
        }
    }
}

impl<C: Into<Color>> From<C> for Background {
    fn from(color: C) -> Self {
        Background::Solid(color.into())
    }
}

/// Shadow style for elements
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur_radius: f32,
    pub spread_radius: f32,
    pub color: Color,
}

impl Shadow {
    pub fn new(offset_x: f32, offset_y: f32, blur_radius: f32, color: impl Into<Color>) -> Self {
        Self {
            offset_x,
            offset_y,
            blur_radius,
            spread_radius: 0.0,
            color: color.into(),
        }
    }

    pub fn with_spread(mut self, spread: f32) -> Self {
        self.spread_radius = spread;
        self
    }
}

/// Display mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Display {
    #[default]
    Flex,
    Block,
    None,
}

/// Flex direction
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlexDirection {
    #[default]
    Row,
    Column,
    RowReverse,
    ColumnReverse,
}

/// Justify content (main axis alignment)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JustifyContent {
    #[default]
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// Align items (cross axis alignment)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlignItems {
    FlexStart,
    FlexEnd,
    Center,
    #[default]
    Stretch,
    Baseline,
}

/// Position type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Position {
    #[default]
    Relative,
    Absolute,
}

/// Responsive size value used by layout conversion.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub enum Dimension {
    Px(f32),
    Percent(f32),
    Auto,
    Fill,
}

impl Dimension {
    pub const AUTO: Self = Self::Auto;
    pub const FILL: Self = Self::Fill;

    pub const fn px(value: f32) -> Self {
        Self::Px(value)
    }

    pub const fn percent(value: f32) -> Self {
        Self::Percent(value)
    }

    pub const fn auto() -> Self {
        Self::Auto
    }

    pub const fn fill() -> Self {
        Self::Fill
    }

    pub fn as_px(self) -> Option<f32> {
        match self {
            Self::Px(value) => Some(value),
            Self::Percent(_) | Self::Auto | Self::Fill => None,
        }
    }
}

impl From<f32> for Dimension {
    fn from(value: f32) -> Self {
        Self::Px(value)
    }
}

/// Explicit sizing contract for layout dimensions and constraints.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DimensionConstraints {
    pub width: Option<Dimension>,
    pub height: Option<Dimension>,
    pub min_width: Option<Dimension>,
    pub min_height: Option<Dimension>,
    pub max_width: Option<Dimension>,
    pub max_height: Option<Dimension>,
}

/// Complete style for an element
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Style {
    // Layout
    pub display: Display,
    pub position: Position,
    pub flex_direction: FlexDirection,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub gap: f32,

    // Sizing
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub min_width: Option<f32>,
    pub min_height: Option<f32>,
    pub max_width: Option<f32>,
    pub max_height: Option<f32>,
    pub dimensions: DimensionConstraints,

    // Spacing
    pub margin: Edges,
    pub padding: Edges,

    // Appearance
    pub background: Background,
    pub border: BorderStyle,
    pub shadow: Option<Shadow>,
    pub opacity: f32,

    // Overflow
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
}

/// Overflow behavior
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Overflow {
    #[default]
    Visible,
    Hidden,
    Scroll,
}

static DEFAULT_STYLE: Style = Style {
    display: Display::Flex,
    position: Position::Relative,
    flex_direction: FlexDirection::Row,
    justify_content: JustifyContent::FlexStart,
    align_items: AlignItems::Stretch,
    flex_grow: 0.0,
    flex_shrink: 0.0,
    gap: 0.0,
    width: None,
    height: None,
    min_width: None,
    min_height: None,
    max_width: None,
    max_height: None,
    dimensions: DimensionConstraints {
        width: None,
        height: None,
        min_width: None,
        min_height: None,
        max_width: None,
        max_height: None,
    },
    margin: Edges::ZERO,
    padding: Edges::ZERO,
    background: Background::NONE,
    border: BorderStyle::NONE,
    shadow: None,
    opacity: 0.0,
    overflow_x: Overflow::Visible,
    overflow_y: Overflow::Visible,
};

static NEW_STYLE: Style = Style {
    opacity: 1.0,
    flex_shrink: 1.0,
    ..DEFAULT_STYLE
};

impl Style {
    #[inline]
    pub fn new() -> Self {
        NEW_STYLE.clone()
    }

    #[inline]
    pub(crate) fn new_ref() -> &'static Self {
        &NEW_STYLE
    }

    #[inline]
    pub(crate) fn default_ref() -> &'static Self {
        &DEFAULT_STYLE
    }

    pub fn set_width_dimension(&mut self, dimension: impl Into<Dimension>) {
        let dimension = dimension.into();
        self.width = dimension.as_px();
        self.dimensions.width = Some(dimension);
    }

    pub fn set_height_dimension(&mut self, dimension: impl Into<Dimension>) {
        let dimension = dimension.into();
        self.height = dimension.as_px();
        self.dimensions.height = Some(dimension);
    }

    pub fn set_min_width_dimension(&mut self, dimension: impl Into<Dimension>) {
        let dimension = dimension.into();
        self.min_width = dimension.as_px();
        self.dimensions.min_width = Some(dimension);
    }

    pub fn set_min_height_dimension(&mut self, dimension: impl Into<Dimension>) {
        let dimension = dimension.into();
        self.min_height = dimension.as_px();
        self.dimensions.min_height = Some(dimension);
    }

    pub fn set_max_width_dimension(&mut self, dimension: impl Into<Dimension>) {
        let dimension = dimension.into();
        self.max_width = dimension.as_px();
        self.dimensions.max_width = Some(dimension);
    }

    pub fn set_max_height_dimension(&mut self, dimension: impl Into<Dimension>) {
        let dimension = dimension.into();
        self.max_height = dimension.as_px();
        self.dimensions.max_height = Some(dimension);
    }
}
