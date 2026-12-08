//! Text that elements hand to the scene without copying it.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
use std::sync::Arc;

/// Maximum UTF-8 bytes stored inline inside [`SharedStr`] without growing its
/// 40-byte stack footprint (`Arc<str>` + `Range<usize>` + discriminant).
const INLINE_CAP: usize = 38;

/// A range of a reference-counted string, a short inline string, or a `String`
/// not shared yet.
///
/// Once shared (or inline), cloning never copies heap text, so an element can
/// paint the same text every frame without allocating.
#[derive(Clone)]
pub struct SharedStr(Repr);

#[derive(Clone)]
enum Repr {
    Shared { text: Arc<str>, range: Range<usize> },
    Inline { len: u8, bytes: [u8; INLINE_CAP] },
    Owned(String),
}

impl SharedStr {
    pub fn new(text: Arc<str>) -> Self {
        let range = 0..text.len();
        Self(Repr::Shared { text, range })
    }

    #[inline]
    fn try_inline(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        if bytes.len() > INLINE_CAP {
            return None;
        }
        let mut buf = [0u8; INLINE_CAP];
        buf[..bytes.len()].copy_from_slice(bytes);
        Some(Self(Repr::Inline {
            len: bytes.len() as u8,
            bytes: buf,
        }))
    }

    /// `range` of `text`. Panics when it is out of bounds or not on a char
    /// boundary, as indexing a `str` does.
    pub fn slice(text: &Arc<str>, range: Range<usize>) -> Self {
        let _ = &text[range.clone()];
        Self(Repr::Shared {
            text: Arc::clone(text),
            range,
        })
    }

    /// A clone that shares the text, moving it into an `Arc` first if it is
    /// still an owned `String`. Inline strings copy directly without heap work.
    #[inline]
    pub fn share(&mut self) -> Self {
        if let Repr::Owned(text) = &mut self.0 {
            *self = Self::new(Arc::from(std::mem::take(text)));
        }
        self.clone()
    }

    /// `range` of this text, relative to its start.
    pub fn sub(&mut self, range: Range<usize>) -> Self {
        let _ = &self.as_str()[range.clone()];
        if let Repr::Inline { len, bytes } = &self.0 {
            // SAFETY: `bytes[..len]` came from a valid `&str`.
            let s = unsafe { std::str::from_utf8_unchecked(&bytes[..*len as usize]) };
            *self = Self::new(Arc::from(s));
        }
        let Self(Repr::Shared { text, range: own }) = self.share() else {
            unreachable!("share leaves non-inline text shared");
        };
        Self(Repr::Shared {
            text,
            range: own.start + range.start..own.start + range.end,
        })
    }

    /// The bytes of the shared text this is, or `None` for text of its own.
    pub(crate) fn shared_range(&self) -> Option<Range<usize>> {
        match &self.0 {
            Repr::Shared { range, .. } => Some(range.clone()),
            Repr::Inline { .. } | Repr::Owned(_) => None,
        }
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Repr::Shared { text, range } => &text[range.clone()],
            Repr::Inline { len, bytes } => {
                // SAFETY: `Inline` is only constructed from valid UTF-8 `&str`/`char`.
                unsafe { std::str::from_utf8_unchecked(&bytes[..*len as usize]) }
            }
            Repr::Owned(text) => text,
        }
    }
}

impl Default for SharedStr {
    #[inline]
    fn default() -> Self {
        Self(Repr::Inline {
            len: 0,
            bytes: [0u8; INLINE_CAP],
        })
    }
}

impl Deref for SharedStr {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for SharedStr {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Debug for SharedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for SharedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl PartialEq for SharedStr {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for SharedStr {}

impl PartialEq<str> for SharedStr {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for SharedStr {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for SharedStr {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl Hash for SharedStr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl From<Arc<str>> for SharedStr {
    fn from(text: Arc<str>) -> Self {
        Self::new(text)
    }
}

impl From<&Arc<str>> for SharedStr {
    fn from(text: &Arc<str>) -> Self {
        Self::new(Arc::clone(text))
    }
}

impl From<String> for SharedStr {
    fn from(text: String) -> Self {
        Self(Repr::Owned(text))
    }
}

impl From<&String> for SharedStr {
    #[inline]
    fn from(text: &String) -> Self {
        Self::from(text.as_str())
    }
}

impl From<&str> for SharedStr {
    #[inline]
    fn from(text: &str) -> Self {
        Self::try_inline(text).unwrap_or_else(|| Self(Repr::Owned(text.to_string())))
    }
}

impl From<char> for SharedStr {
    #[inline]
    fn from(c: char) -> Self {
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        Self::try_inline(s).expect("a single UTF-8 char always fits inline")
    }
}

impl From<SharedStr> for String {
    fn from(text: SharedStr) -> Self {
        match text.0 {
            Repr::Owned(text) => text,
            Repr::Inline { .. } | Repr::Shared { .. } => text.as_str().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_share_the_text() {
        let text: Arc<str> = Arc::from("hello world");
        let mut word = SharedStr::slice(&text, 6..11);
        assert_eq!(word, "world");
        assert_eq!(word.sub(1..3), "or");
        assert_eq!(Arc::strong_count(&text), 2);
    }

    #[test]
    fn owned_text_is_moved_into_an_arc_once() {
        let mut text = SharedStr::from(String::from("label"));
        let shared = text.share();
        assert_eq!(shared, "label");
        let Repr::Shared { text: arc, .. } = &text.0 else {
            panic!("share keeps the text shared");
        };
        assert_eq!(Arc::strong_count(arc), 2);
    }

    #[test]
    #[should_panic]
    fn slice_off_a_char_boundary_panics() {
        let text: Arc<str> = Arc::from("é");
        let _ = SharedStr::slice(&text, 0..1);
    }
}
