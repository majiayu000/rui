//! Wrapped and rich text measurement requests retained across layout passes.

use super::*;

/// Lines of a wrapped text, filled in once layout has given it a width.
pub(crate) type WrappedLines = Rc<RefCell<Option<Arc<WrappedText>>>>;

/// What a wrapped text leaf needs to be measured at any width.
#[derive(Debug, Clone)]
pub(crate) struct TextWrapRequest {
    pub(crate) content: SharedStr,
    pub(crate) font_size: f32,
    pub(crate) font_weight: u16,
    pub(crate) font_family: Option<Arc<str>>,
    pub(crate) line_height: f32,
    pub(crate) max_lines: Option<usize>,
    cached_hash: Cell<Option<(usize, usize, u64)>>,
}

impl PartialEq for TextWrapRequest {
    fn eq(&self, other: &Self) -> bool {
        self.font_size == other.font_size
            && self.font_weight == other.font_weight
            && self.line_height == other.line_height
            && self.max_lines == other.max_lines
            && self.font_family == other.font_family
            && self.content == other.content
    }
}

impl TextWrapRequest {
    pub(crate) fn new(
        content: SharedStr,
        font_size: f32,
        font_weight: u16,
        font_family: Option<Arc<str>>,
        line_height: f32,
        max_lines: Option<usize>,
    ) -> Self {
        Self {
            content,
            font_size,
            font_weight,
            font_family,
            line_height,
            max_lines,
            cached_hash: Cell::new(None),
        }
    }

    fn request(&self) -> TextRequest<'_> {
        TextRequest::new(
            &self.content,
            self.font_size,
            self.font_weight,
            self.font_family.as_deref(),
            self.line_height,
        )
    }

    fn wrap(&self, measurer: &mut TextMeasureCache, width: f32) -> Arc<WrappedText> {
        match measurer.wrap_shared_cached(
            &self.content,
            self.request(),
            width,
            self.max_lines,
            &self.cached_hash,
        ) {
            Ok(wrapped) => wrapped,
            Err(err) => panic!("text layout failed: {:?}", err),
        }
    }

    fn wrapped_size(&self, measurer: &mut TextMeasureCache, width: f32) -> Size {
        match measurer.wrapped_size_cached(
            &self.content,
            self.request(),
            width,
            self.max_lines,
            &self.cached_hash,
        ) {
            Ok(size) => size,
            Err(err) => panic!("text layout failed: {:?}", err),
        }
    }
}

/// Lines of a rich text, filled in once layout has given it a width.
pub(crate) type RichLines = Rc<RefCell<Option<Arc<RichWrapped>>>>;

/// What a rich text leaf needs to be measured at any width.
#[derive(Debug, Clone)]
pub(crate) struct RichWrapRequest {
    pub(crate) content: Arc<str>,
    pub(crate) spans: Vec<RichSpan>,
    pub(crate) max_lines: Option<usize>,
    cached_hash: Cell<Option<u64>>,
}

impl PartialEq for RichWrapRequest {
    fn eq(&self, other: &Self) -> bool {
        self.max_lines == other.max_lines
            && self.spans == other.spans
            && (Arc::ptr_eq(&self.content, &other.content) || self.content == other.content)
    }
}

impl RichWrapRequest {
    pub(crate) fn new(content: Arc<str>, spans: Vec<RichSpan>, max_lines: Option<usize>) -> Self {
        Self {
            content,
            spans,
            max_lines,
            cached_hash: Cell::new(None),
        }
    }
}

#[derive(Debug)]
pub(crate) enum MeasuredText {
    Plain {
        request: TextWrapRequest,
        lines: WrappedLines,
        last_broken: Cell<Option<(u32, usize)>>,
    },
    Rich {
        request: RichWrapRequest,
        lines: RichLines,
        last_broken: Cell<Option<(u32, usize)>>,
    },
}

impl MeasuredText {
    pub(super) fn size(&self, measurer: &mut TextMeasureCache, width: f32) -> Size {
        match self {
            Self::Plain { request, .. } => request.wrapped_size(measurer, width),
            Self::Rich { request, .. } => match measurer.wrapped_rich_size_cached(
                &request.content,
                &request.spans,
                width,
                request.max_lines,
                &request.cached_hash,
            ) {
                Ok(size) => size,
                Err(err) => panic!("rich text layout failed: {:?}", err),
            },
        }
    }

    /// Break the text at its final `width` and hand the lines to its element.
    pub(super) fn break_lines(&self, measurer: &mut TextMeasureCache, width: f32, font_gen: usize) {
        let key = (width.to_bits(), font_gen);
        match self {
            Self::Plain {
                request,
                lines,
                last_broken,
            } => {
                if last_broken.get() == Some(key) && lines.borrow().is_some() {
                    return;
                }
                *lines.borrow_mut() = Some(request.wrap(measurer, width));
                last_broken.set(Some(key));
            }
            Self::Rich {
                request,
                lines,
                last_broken,
            } => {
                if last_broken.get() == Some(key) && lines.borrow().is_some() {
                    return;
                }
                let wrapped = measurer.wrap_rich_cached(
                    &request.content,
                    &request.spans,
                    width,
                    request.max_lines,
                    &request.cached_hash,
                );
                match wrapped {
                    Ok(wrapped) => {
                        *lines.borrow_mut() = Some(wrapped);
                        last_broken.set(Some(key));
                    }
                    Err(err) => panic!("rich text layout failed: {:?}", err),
                }
            }
        }
    }

    pub(super) fn same_request(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Plain { request: a, .. }, Self::Plain { request: b, .. }) => a == b,
            (Self::Rich { request: a, .. }, Self::Rich { request: b, .. }) => a == b,
            _ => false,
        }
    }

    pub(super) fn copy_cached_hash_from(&self, previous: &Self) {
        match (self, previous) {
            (Self::Plain { request: a, .. }, Self::Plain { request: b, .. }) => {
                a.cached_hash.set(b.cached_hash.get());
            }
            (Self::Rich { request: a, .. }, Self::Rich { request: b, .. }) => {
                a.cached_hash.set(b.cached_hash.get());
            }
            _ => {}
        }
    }

    pub(super) fn needs_lines(&self) -> bool {
        match self {
            Self::Plain { lines, .. } => lines.borrow().is_none(),
            Self::Rich { lines, .. } => lines.borrow().is_none(),
        }
    }
}

/// Where in the previous pass's nodes one element's nodes are, in creation order.
pub(super) type OwnedNodes = SmallVec<[u32; 1]>;

