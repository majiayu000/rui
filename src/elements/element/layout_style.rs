//! Conversion and comparison between RUI [`Style`] and Taffy layout styles.

use super::*;

fn dimension_to_taffy(dimension: StyleDimension) -> Dimension {
    match dimension {
        StyleDimension::Px(value) => Dimension::Length(value),
        StyleDimension::Percent(value) => Dimension::Percent(value / 100.0),
        StyleDimension::Auto => Dimension::Auto,
        StyleDimension::Fill => Dimension::Percent(1.0),
    }
}

pub(super) fn dimension_or_px(
    dimension: Option<StyleDimension>,
    pixels: Option<f32>,
    fallback: Dimension,
) -> Dimension {
    dimension
        .map(dimension_to_taffy)
        .or_else(|| pixels.map(Dimension::Length))
        .unwrap_or(fallback)
}

pub(crate) fn style_dimension_or(
    dimension: Option<StyleDimension>,
    pixels: Option<f32>,
    fallback: Dimension,
) -> Dimension {
    dimension_or_px(dimension, pixels, fallback)
}

/// Convert Taffy style to our style
pub fn style_to_taffy(style: &Style) -> taffy::Style {
    style_to_taffy_with_size(style, None)
}

pub(super) fn style_to_taffy_with_size(
    style: &Style,
    size_override: Option<taffy::Size<Dimension>>,
) -> taffy::Style {
    let size = size_override.unwrap_or_else(|| taffy::Size {
        width: dimension_or_px(style.dimensions.width, style.width, Dimension::Auto),
        height: dimension_or_px(style.dimensions.height, style.height, Dimension::Auto),
    });
    taffy::Style {
        display: match style.display {
            crate::core::style::Display::Flex => taffy::Display::Flex,
            crate::core::style::Display::Block => taffy::Display::Block,
            crate::core::style::Display::None => taffy::Display::None,
        },
        position: match style.position {
            crate::core::style::Position::Relative => taffy::Position::Relative,
            crate::core::style::Position::Absolute => taffy::Position::Absolute,
        },
        flex_direction: match style.flex_direction {
            crate::core::style::FlexDirection::Row => taffy::FlexDirection::Row,
            crate::core::style::FlexDirection::Column => taffy::FlexDirection::Column,
            crate::core::style::FlexDirection::RowReverse => taffy::FlexDirection::RowReverse,
            crate::core::style::FlexDirection::ColumnReverse => taffy::FlexDirection::ColumnReverse,
        },
        justify_content: Some(match style.justify_content {
            crate::core::style::JustifyContent::FlexStart => taffy::JustifyContent::FlexStart,
            crate::core::style::JustifyContent::FlexEnd => taffy::JustifyContent::FlexEnd,
            crate::core::style::JustifyContent::Center => taffy::JustifyContent::Center,
            crate::core::style::JustifyContent::SpaceBetween => taffy::JustifyContent::SpaceBetween,
            crate::core::style::JustifyContent::SpaceAround => taffy::JustifyContent::SpaceAround,
            crate::core::style::JustifyContent::SpaceEvenly => taffy::JustifyContent::SpaceEvenly,
        }),
        align_items: Some(match style.align_items {
            crate::core::style::AlignItems::FlexStart => taffy::AlignItems::FlexStart,
            crate::core::style::AlignItems::FlexEnd => taffy::AlignItems::FlexEnd,
            crate::core::style::AlignItems::Center => taffy::AlignItems::Center,
            crate::core::style::AlignItems::Stretch => taffy::AlignItems::Stretch,
            crate::core::style::AlignItems::Baseline => taffy::AlignItems::Baseline,
        }),
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        gap: taffy::Size {
            width: LengthPercentage::Length(style.gap),
            height: LengthPercentage::Length(style.gap),
        },
        size,
        min_size: taffy::Size {
            width: dimension_or_px(style.dimensions.min_width, style.min_width, Dimension::Auto),
            height: dimension_or_px(
                style.dimensions.min_height,
                style.min_height,
                Dimension::Auto,
            ),
        },
        max_size: taffy::Size {
            width: dimension_or_px(style.dimensions.max_width, style.max_width, Dimension::Auto),
            height: dimension_or_px(
                style.dimensions.max_height,
                style.max_height,
                Dimension::Auto,
            ),
        },
        margin: taffy::Rect {
            top: LengthPercentageAuto::Length(style.margin.top),
            right: LengthPercentageAuto::Length(style.margin.right),
            bottom: LengthPercentageAuto::Length(style.margin.bottom),
            left: LengthPercentageAuto::Length(style.margin.left),
        },
        padding: taffy::Rect {
            top: LengthPercentage::Length(style.padding.top),
            right: LengthPercentage::Length(style.padding.right),
            bottom: LengthPercentage::Length(style.padding.bottom),
            left: LengthPercentage::Length(style.padding.left),
        },
        ..Default::default()
    }
}

/// True when `existing` equals `style_to_taffy_with_size(style, size_override)`
/// without allocating or constructing a temporary `taffy::Style`.
#[inline]
pub(super) fn taffy_style_matches(
    existing: &taffy::Style,
    style: &Style,
    size_override: Option<taffy::Size<Dimension>>,
) -> bool {
    let display = match style.display {
        crate::core::style::Display::Flex => taffy::Display::Flex,
        crate::core::style::Display::Block => taffy::Display::Block,
        crate::core::style::Display::None => taffy::Display::None,
    };
    let position = match style.position {
        crate::core::style::Position::Relative => taffy::Position::Relative,
        crate::core::style::Position::Absolute => taffy::Position::Absolute,
    };
    let flex_direction = match style.flex_direction {
        crate::core::style::FlexDirection::Row => taffy::FlexDirection::Row,
        crate::core::style::FlexDirection::Column => taffy::FlexDirection::Column,
        crate::core::style::FlexDirection::RowReverse => taffy::FlexDirection::RowReverse,
        crate::core::style::FlexDirection::ColumnReverse => taffy::FlexDirection::ColumnReverse,
    };
    let justify_content = Some(match style.justify_content {
        crate::core::style::JustifyContent::FlexStart => taffy::JustifyContent::FlexStart,
        crate::core::style::JustifyContent::FlexEnd => taffy::JustifyContent::FlexEnd,
        crate::core::style::JustifyContent::Center => taffy::JustifyContent::Center,
        crate::core::style::JustifyContent::SpaceBetween => taffy::JustifyContent::SpaceBetween,
        crate::core::style::JustifyContent::SpaceAround => taffy::JustifyContent::SpaceAround,
        crate::core::style::JustifyContent::SpaceEvenly => taffy::JustifyContent::SpaceEvenly,
    });
    let align_items = Some(match style.align_items {
        crate::core::style::AlignItems::FlexStart => taffy::AlignItems::FlexStart,
        crate::core::style::AlignItems::FlexEnd => taffy::AlignItems::FlexEnd,
        crate::core::style::AlignItems::Center => taffy::AlignItems::Center,
        crate::core::style::AlignItems::Stretch => taffy::AlignItems::Stretch,
        crate::core::style::AlignItems::Baseline => taffy::AlignItems::Baseline,
    });
    let size = size_override.unwrap_or_else(|| taffy::Size {
        width: dimension_or_px(style.dimensions.width, style.width, Dimension::Auto),
        height: dimension_or_px(style.dimensions.height, style.height, Dimension::Auto),
    });
    let min_size = taffy::Size {
        width: dimension_or_px(style.dimensions.min_width, style.min_width, Dimension::Auto),
        height: dimension_or_px(
            style.dimensions.min_height,
            style.min_height,
            Dimension::Auto,
        ),
    };
    let max_size = taffy::Size {
        width: dimension_or_px(style.dimensions.max_width, style.max_width, Dimension::Auto),
        height: dimension_or_px(
            style.dimensions.max_height,
            style.max_height,
            Dimension::Auto,
        ),
    };
    let margin = taffy::Rect {
        top: LengthPercentageAuto::Length(style.margin.top),
        right: LengthPercentageAuto::Length(style.margin.right),
        bottom: LengthPercentageAuto::Length(style.margin.bottom),
        left: LengthPercentageAuto::Length(style.margin.left),
    };
    let padding = taffy::Rect {
        top: LengthPercentage::Length(style.padding.top),
        right: LengthPercentage::Length(style.padding.right),
        bottom: LengthPercentage::Length(style.padding.bottom),
        left: LengthPercentage::Length(style.padding.left),
    };
    let gap = taffy::Size {
        width: LengthPercentage::Length(style.gap),
        height: LengthPercentage::Length(style.gap),
    };

    existing.display == display
        && existing.position == position
        && existing.flex_direction == flex_direction
        && existing.justify_content == justify_content
        && existing.align_items == align_items
        && existing.flex_grow == style.flex_grow
        && existing.flex_shrink == style.flex_shrink
        && existing.size == size
        && existing.min_size == min_size
        && existing.max_size == max_size
        && existing.margin == margin
        && existing.padding == padding
        && existing.gap == gap
        && !existing.item_is_table
        && existing.box_sizing == taffy::BoxSizing::BorderBox
        && existing.overflow
            == taffy::Point {
                x: taffy::Overflow::Visible,
                y: taffy::Overflow::Visible,
            }
        && existing.scrollbar_width == 0.0
        && existing.inset == taffy::Rect::auto()
        && existing.aspect_ratio.is_none()
        && existing.border == taffy::Rect::zero()
        && existing.align_self.is_none()
        && existing.justify_self.is_none()
        && existing.justify_items.is_none()
        && existing.align_content.is_none()
        && existing.flex_wrap == taffy::FlexWrap::NoWrap
        && existing.flex_basis == Dimension::Auto
        && existing.grid_template_rows.is_empty()
        && existing.grid_template_columns.is_empty()
        && existing.grid_auto_rows.is_empty()
        && existing.grid_auto_columns.is_empty()
        && existing.grid_auto_flow == taffy::GridAutoFlow::Row
        && existing.grid_row == taffy::Line::auto()
        && existing.grid_column == taffy::Line::auto()
}
