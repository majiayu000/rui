//! Process-level loading of the system font set used for text measurement.
//!
//! Font faces are parsed once per process and shared through an `Arc`, because
//! the measurement caches that hold them are rebuilt far more often than the
//! font set changes. Loading is deliberately *retryable*: an empty result is
//! never stored, so a transient read failure cannot freeze an empty font set
//! into the rest of the process lifetime.

use crate::renderer::font_registry::{add_installed_family, added_faces};
use crate::renderer::text_shaping::{FontBytes, TextShapingFont};
use std::borrow::Cow;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Maximum number of faces probed inside a single font collection file.
const MAX_FACES_PER_FILE: u32 = 16;

/// Font files by family, probed in order; missing files are skipped. macOS
/// first, then the paths Debian, Fedora and Arch install common families to,
/// each Linux text family with its bold face so `bold()` text has one.
#[cfg(all(not(windows), not(all(target_arch = "wasm32", target_os = "unknown"))))]
const FONT_CANDIDATES: [(&str, &str); 44] = [
    ("Arial", "/System/Library/Fonts/Supplemental/Arial.ttf"),
    ("Arial", "/System/Library/Fonts/Supplemental/Arial Bold.ttf"),
    ("Arial", "/Library/Fonts/Arial.ttf"),
    (
        "Arial Unicode",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    ),
    ("Arial Unicode", "/Library/Fonts/Arial Unicode.ttf"),
    ("Helvetica", "/System/Library/Fonts/Helvetica.ttc"),
    ("Helvetica Neue", "/System/Library/Fonts/HelveticaNeue.ttc"),
    ("Geneva", "/System/Library/Fonts/Geneva.ttf"),
    ("SF Pro", "/System/Library/Fonts/SFNS.ttf"),
    ("SF Mono", "/System/Library/Fonts/SFNSMono.ttf"),
    ("SF Hebrew", "/System/Library/Fonts/SFHebrew.ttf"),
    ("SF Arabic", "/System/Library/Fonts/SFArabic.ttf"),
    ("Geeza Pro", "/System/Library/Fonts/GeezaPro.ttc"),
    (
        "Hiragino Sans GB",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
    ),
    ("STHeiti", "/System/Library/Fonts/STHeiti Medium.ttc"),
    // The faces macOS itself falls back to for Devanagari and Thai: Arial
    // Unicode has the letters but forms few conjuncts.
    ("Kohinoor Devanagari", "/System/Library/Fonts/Kohinoor.ttc"),
    ("Thonburi", "/System/Library/Fonts/ThonburiUI.ttc"),
    (
        "Apple Color Emoji",
        "/System/Library/Fonts/Apple Color Emoji.ttc",
    ),
    ("Apple Symbols", "/System/Library/Fonts/Apple Symbols.ttf"),
    (
        "DejaVu Sans",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ),
    (
        "DejaVu Sans",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ),
    (
        "Liberation Sans",
        "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
    ),
    (
        "Liberation Sans",
        "/usr/share/fonts/truetype/liberation2/LiberationSans-Bold.ttf",
    ),
    (
        "Noto Sans CJK",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ),
    (
        "Noto Sans Arabic",
        "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
    ),
    (
        "Noto Sans Devanagari",
        "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf",
    ),
    (
        "Noto Sans Thai",
        "/usr/share/fonts/truetype/noto/NotoSansThai-Regular.ttf",
    ),
    (
        "Noto Color Emoji",
        "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
    ),
    (
        "Liberation Sans",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ),
    (
        "Liberation Sans",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    ),
    (
        "Noto Sans",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    ),
    (
        "Noto Sans",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    ),
    (
        "DejaVu Sans",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
    ),
    (
        "DejaVu Sans",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
    ),
    (
        "Liberation Sans",
        "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf",
    ),
    (
        "Liberation Sans",
        "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
    ),
    (
        "Noto Sans",
        "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
    ),
    (
        "Noto Sans",
        "/usr/share/fonts/google-noto/NotoSans-Bold.ttf",
    ),
    ("DejaVu Sans", "/usr/share/fonts/TTF/DejaVuSans.ttf"),
    ("DejaVu Sans", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf"),
    ("Noto Sans", "/usr/share/fonts/noto/NotoSans-Regular.ttf"),
    ("Noto Sans", "/usr/share/fonts/noto/NotoSans-Bold.ttf"),
    // Last, so fallback tries them after every upright face: emphasis asks
    // for them as `"Arial Italic"`.
    (
        "Arial",
        "/System/Library/Fonts/Supplemental/Arial Italic.ttf",
    ),
    (
        "Arial",
        "/System/Library/Fonts/Supplemental/Arial Bold Italic.ttf",
    ),
];

/// Font files by family under the Windows fonts directory.
#[cfg(windows)]
const WINDOWS_FONT_CANDIDATES: [(&str, &str); 7] = [
    ("Segoe UI", "segoeui.ttf"),
    ("Segoe UI", "segoeuib.ttf"),
    ("Arial", "arial.ttf"),
    ("Arial", "arialbd.ttf"),
    ("Segoe UI Symbol", "seguisym.ttf"),
    ("Microsoft YaHei", "msyh.ttc"),
    ("Consolas", "consola.ttf"),
];

#[cfg(all(not(windows), not(all(target_arch = "wasm32", target_os = "unknown"))))]
pub(crate) fn font_candidates() -> impl Iterator<Item = (&'static str, Cow<'static, str>)> {
    FONT_CANDIDATES
        .into_iter()
        .map(|(family, path)| (family, Cow::Borrowed(path)))
}

// A browser has no process font filesystem. It uses its registered font data.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub(crate) fn font_candidates() -> impl Iterator<Item = (&'static str, Cow<'static, str>)> {
    std::iter::empty()
}

#[cfg(windows)]
fn font_candidates() -> impl Iterator<Item = (&'static str, Cow<'static, str>)> {
    let fonts = std::path::Path::new(
        &std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()),
    )
    .join("Fonts");
    WINDOWS_FONT_CANDIDATES
        .into_iter()
        .map(move |(family, file)| {
            (
                family,
                Cow::Owned(fonts.join(file).to_string_lossy().into_owned()),
            )
        })
}

/// A lazily populated, process-wide resource set that tolerates load failures.
///
/// An empty load result is handed back to the caller but never cached, so the
/// next caller retries the load instead of inheriting a permanently empty set.
/// Callers are expected to turn an empty set into an explicit error rather than
/// rendering without it.
pub(crate) struct RetryableResourceSet<T> {
    slot: Mutex<Option<Arc<Vec<T>>>>,
    loads: AtomicUsize,
    generation: AtomicUsize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FontLoadError {
    pub(crate) path: String,
    pub(crate) kind: std::io::ErrorKind,
    pub(crate) message: String,
}

impl FontLoadError {
    pub(crate) fn new(path: &str, error: std::io::Error) -> Self {
        Self {
            path: path.to_string(),
            kind: error.kind(),
            message: error.to_string(),
        }
    }

    pub(crate) fn invalid_data(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_string(),
            kind: std::io::ErrorKind::InvalidData,
            message: message.into(),
        }
    }
}

pub(crate) struct ResourceLoad<T> {
    resources: Vec<T>,
    cacheable: bool,
    error: Option<FontLoadError>,
}

impl<T> ResourceLoad<T> {
    fn complete(resources: Vec<T>) -> Self {
        Self {
            resources,
            cacheable: true,
            error: None,
        }
    }

    #[cfg(test)]
    fn retryable(resources: Vec<T>) -> Self {
        Self {
            resources,
            cacheable: false,
            error: None,
        }
    }

    fn retryable_with_error(resources: Vec<T>, error: FontLoadError) -> Self {
        Self {
            resources,
            cacheable: false,
            error: Some(error),
        }
    }
}

pub(crate) struct ResourceSnapshot<T> {
    pub(crate) resources: Arc<Vec<T>>,
    pub(crate) retryable: bool,
    pub(crate) generation: usize,
    pub(crate) error: Option<FontLoadError>,
}

impl<T> RetryableResourceSet<T> {
    pub(crate) const fn new() -> Self {
        Self {
            slot: Mutex::new(None),
            loads: AtomicUsize::new(0),
            generation: AtomicUsize::new(0),
        }
    }

    /// Number of times the loader has actually run. Used by tests to prove that
    /// a successful load is not repeated, and that an empty one is retried.
    #[cfg(test)]
    pub(crate) fn load_count(&self) -> usize {
        self.loads.load(Ordering::Relaxed)
    }

    pub(crate) fn get_or_load(
        &self,
        load: impl FnOnce() -> ResourceLoad<T>,
    ) -> ResourceSnapshot<T> {
        // The slot is only written after `load` returns, so a loader that panics
        // cannot leave a half-built value behind: a poisoned lock still guards a
        // valid `Option`. Recovering it keeps one caller's panic from turning
        // every later load into an unrelated panic.
        let mut slot = match self.slot.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(cached) = slot.as_ref() {
            return ResourceSnapshot {
                resources: Arc::clone(cached),
                retryable: false,
                generation: self.generation.load(Ordering::Acquire),
                error: None,
            };
        }

        self.loads.fetch_add(1, Ordering::Relaxed);
        let loaded = load();
        let resources = Arc::new(loaded.resources);
        let retryable = resources.is_empty() || !loaded.cacheable;
        let generation = if !retryable {
            *slot = Some(Arc::clone(&resources));
            self.generation.fetch_add(1, Ordering::AcqRel) + 1
        } else {
            self.generation.load(Ordering::Acquire)
        };
        ResourceSnapshot {
            resources,
            retryable,
            generation,
            error: loaded.error,
        }
    }

    pub(crate) fn reload(&self, load: impl FnOnce() -> ResourceLoad<T>) -> ResourceSnapshot<T> {
        let mut slot = match self.slot.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        self.loads.fetch_add(1, Ordering::Relaxed);
        let loaded = load();
        let resources = Arc::new(loaded.resources);
        let retryable = resources.is_empty() || !loaded.cacheable;
        let generation = if !retryable {
            *slot = Some(Arc::clone(&resources));
            self.generation.fetch_add(1, Ordering::AcqRel) + 1
        } else {
            self.generation.load(Ordering::Acquire)
        };
        ResourceSnapshot {
            resources,
            retryable,
            generation,
            error: loaded.error,
        }
    }
}

static SYSTEM_TEXT_FONTS: RetryableResourceSet<TextShapingFont> = RetryableResourceSet::new();

/// Shared system font set for this process, loading it on first use.
///
/// Returns an empty set when no candidate font could be read; callers must
/// surface that as [`crate::renderer::text::TextError::MissingFont`] instead of
/// measuring without fonts.
pub(crate) fn load_system_fonts() -> ResourceSnapshot<TextShapingFont> {
    SYSTEM_TEXT_FONTS.get_or_load(load_system_fonts_uncached)
}

pub(crate) fn system_font_generation() -> usize {
    SYSTEM_TEXT_FONTS.generation.load(Ordering::Acquire)
}

pub(crate) fn reload_system_fonts_for_family(
    family: &str,
) -> Result<Option<ResourceSnapshot<TextShapingFont>>, FontLoadError> {
    let has_available_candidate =
        has_available_candidate_with(family, |path| std::path::Path::new(path).try_exists())?;
    Ok((has_available_candidate || add_installed_family(family)).then(reload_system_fonts))
}

/// Loads the font set again, with the faces added since, and publishes it.
pub(crate) fn reload_system_fonts() -> ResourceSnapshot<TextShapingFont> {
    SYSTEM_TEXT_FONTS.reload(load_system_fonts_uncached)
}

fn has_available_candidate_with(
    family: &str,
    mut try_exists: impl FnMut(&str) -> std::io::Result<bool>,
) -> Result<bool, FontLoadError> {
    for (candidate_family, path) in font_candidates() {
        if candidate_family.eq_ignore_ascii_case(family) {
            match try_exists(&path) {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(error) => return Err(FontLoadError::new(&path, error)),
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
pub(crate) fn system_font_load_count() -> usize {
    SYSTEM_TEXT_FONTS.load_count()
}

fn load_system_fonts_uncached() -> ResourceLoad<TextShapingFont> {
    let mut fonts = Vec::new();
    let mut first_error = None;
    for (family, path) in font_candidates() {
        if let Err(error) = load_font_faces(family, &path, &mut fonts)
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    fonts.extend(added_faces());
    match first_error {
        Some(error) => ResourceLoad::retryable_with_error(fonts, error),
        None => ResourceLoad::complete(fonts),
    }
}

fn load_font_faces(
    family: &str,
    path: &str,
    fonts: &mut Vec<TextShapingFont>,
) -> Result<(), FontLoadError> {
    load_font_faces_with(family, path, fonts, read_font_file)
}

#[cfg(unix)]
pub(crate) fn read_font_file(path: &str) -> std::io::Result<FontBytes> {
    MappedFile::open(path).map(FontBytes::Mapped)
}

#[cfg(not(unix))]
pub(crate) fn read_font_file(path: &str) -> std::io::Result<FontBytes> {
    std::fs::read(path).map(FontBytes::Owned)
}

#[cfg(unix)]
unsafe extern "C" {
    fn mmap(
        addr: *mut std::ffi::c_void,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: i64,
    ) -> *mut std::ffi::c_void;
    fn munmap(addr: *mut std::ffi::c_void, len: usize) -> i32;
}

/// A read-only private mapping of a whole file.
#[cfg(unix)]
#[derive(Debug)]
pub(crate) struct MappedFile {
    ptr: *const u8,
    len: usize,
}

// SAFETY: the mapping is read-only and owned by this value alone.
#[cfg(unix)]
unsafe impl Send for MappedFile {}
#[cfg(unix)]
unsafe impl Sync for MappedFile {}

#[cfg(unix)]
impl MappedFile {
    const PROT_READ: i32 = 0x1;
    const MAP_PRIVATE: i32 = 0x2;

    fn open(path: &str) -> std::io::Result<Self> {
        use std::os::fd::AsRawFd;

        let file = std::fs::File::open(path)?;
        let len = usize::try_from(file.metadata()?.len()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "font file too large")
        })?;
        if len == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "font file is empty",
            ));
        }
        // SAFETY: a fresh read-only private mapping of an open file; the descriptor
        // may close afterwards. System font files are not rewritten while the
        // process runs, the same assumption every mapping font loader makes.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                Self::PROT_READ,
                Self::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr as isize == -1 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self {
            ptr: ptr as *const u8,
            len,
        })
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` maps `len` readable bytes until `drop`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

#[cfg(unix)]
impl Drop for MappedFile {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly the region `open` mapped, once.
        unsafe { munmap(self.ptr as *mut std::ffi::c_void, self.len) };
    }
}

fn load_font_faces_with(
    family: &str,
    path: &str,
    fonts: &mut Vec<TextShapingFont>,
    read: impl FnOnce(&str) -> std::io::Result<FontBytes>,
) -> Result<(), FontLoadError> {
    let bytes = match read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(FontLoadError::new(path, error)),
    };
    let data = Arc::new(bytes);
    let face_count = font_face_count(path, data.as_slice())?;

    for index in 0..face_count {
        if let Some(font) = TextShapingFont::new(family, index, Arc::clone(&data)) {
            fonts.push(font);
            continue;
        }
        return Err(FontLoadError::invalid_data(
            path,
            format!("font face {index} cannot be parsed"),
        ));
    }
    Ok(())
}

fn font_face_count(path: &str, data: &[u8]) -> Result<u32, FontLoadError> {
    if !data.starts_with(b"ttcf") {
        return Ok(1);
    }
    let Some(count_bytes) = data.get(8..12) else {
        return Err(FontLoadError::invalid_data(
            path,
            "font collection header is truncated",
        ));
    };
    let count = u32::from_be_bytes([
        count_bytes[0],
        count_bytes[1],
        count_bytes[2],
        count_bytes[3],
    ]);
    if count == 0 || count > MAX_FACES_PER_FILE {
        return Err(FontLoadError::invalid_data(
            path,
            format!("font collection declares unsupported face count {count}"),
        ));
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_load_is_not_cached_and_is_retried() {
        let set = RetryableResourceSet::<u32>::new();

        let first = set.get_or_load(|| ResourceLoad::complete(Vec::new()));
        assert!(first.resources.is_empty());
        assert!(first.retryable);
        assert_eq!(set.load_count(), 1);

        // A second caller must get a fresh attempt rather than the empty set.
        let second = set.get_or_load(|| ResourceLoad::complete(vec![7]));
        assert_eq!(second.resources.as_slice(), [7]);
        assert!(!second.retryable);
        assert_eq!(set.load_count(), 2);
    }

    #[test]
    fn partial_load_is_not_cached_and_is_retried() {
        let set = RetryableResourceSet::<u32>::new();

        let first = set.get_or_load(|| ResourceLoad::retryable(vec![1]));
        assert_eq!(first.resources.as_slice(), [1]);
        assert!(first.retryable);

        let second = set.get_or_load(|| ResourceLoad::complete(vec![1, 2]));
        assert_eq!(second.resources.as_slice(), [1, 2]);
        assert!(!second.retryable);
        assert_eq!(set.load_count(), 2);
    }

    #[test]
    fn retrying_caller_reuses_a_snapshot_published_by_another_caller() {
        let set = RetryableResourceSet::<u32>::new();
        let first = set.get_or_load(|| ResourceLoad::complete(Vec::new()));
        assert!(first.retryable);

        let published = set.get_or_load(|| ResourceLoad::complete(vec![9]));
        let recovered = set.get_or_load(|| panic!("a published snapshot must prevent reparsing"));

        assert_eq!(set.load_count(), 2);
        assert_eq!(published.generation, recovered.generation);
        assert!(Arc::ptr_eq(&published.resources, &recovered.resources));
    }

    #[test]
    fn non_not_found_io_error_preserves_path_and_kind() {
        let mut fonts = Vec::new();
        let error = match load_font_faces_with("Test", "/denied/font.ttf", &mut fonts, |_| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "permission denied by test",
            ))
        }) {
            Ok(()) => panic!("permission denied must not be treated as a missing optional font"),
            Err(error) => error,
        };

        assert_eq!(error.path, "/denied/font.ttf");
        assert_eq!(error.kind, std::io::ErrorKind::PermissionDenied);
        assert!(error.message.contains("permission denied by test"));
        assert!(fonts.is_empty());
    }

    #[test]
    fn malformed_font_data_is_an_explicit_retryable_error() {
        let mut fonts = Vec::new();
        let error = load_font_faces_with("Broken", "/fonts/broken.ttf", &mut fonts, |_| {
            Ok(FontBytes::Owned(b"not a font".to_vec()))
        })
        .expect_err("readable malformed font data must not be cached as a successful load");

        assert_eq!(error.path, "/fonts/broken.ttf");
        assert_eq!(error.kind, std::io::ErrorKind::InvalidData);
        assert!(error.message.contains("face 0 cannot be parsed"));
        assert!(fonts.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn mapped_font_file_reads_the_same_bytes_as_the_file() {
        let path = std::env::temp_dir().join(format!("rui-mapped-font-{}", std::process::id()));
        let bytes: Vec<u8> = (0..10_000u32).map(|n| (n % 251) as u8).collect();
        std::fs::write(&path, &bytes).expect("write temp file");

        let mapped = MappedFile::open(path.to_str().expect("utf-8 temp path"));
        std::fs::remove_file(&path).expect("remove temp file");
        let mapped = mapped.expect("map temp file");
        assert_eq!(mapped.as_slice(), bytes.as_slice());

        let empty = path.with_extension("empty");
        std::fs::write(&empty, b"").expect("write empty file");
        let error = MappedFile::open(empty.to_str().expect("utf-8 temp path"))
            .expect_err("an empty font file must be an explicit error");
        std::fs::remove_file(&empty).expect("remove empty file");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn font_collection_face_count_is_validated() {
        let mut header = b"ttcf\0\x01\0\0".to_vec();
        header.extend_from_slice(&2_u32.to_be_bytes());
        assert_eq!(font_face_count("two.ttc", &header), Ok(2));

        header[8..12].copy_from_slice(&0_u32.to_be_bytes());
        let error = font_face_count("empty.ttc", &header)
            .expect_err("a collection must declare at least one face");
        assert_eq!(error.kind, std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn candidate_metadata_error_preserves_path_and_kind() {
        let error = has_available_candidate_with("Arial", |path| {
            if path.to_ascii_lowercase().ends_with("arial.ttf") {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "metadata denied by test",
                ))
            } else {
                Ok(false)
            }
        })
        .expect_err("metadata errors must not look like an unavailable font family");

        assert!(error.path.to_ascii_lowercase().ends_with("arial.ttf"));
        assert_eq!(error.kind, std::io::ErrorKind::PermissionDenied);
        assert!(error.message.contains("metadata denied by test"));
    }

    #[test]
    fn successful_load_is_cached_and_shared() {
        let set = RetryableResourceSet::<u32>::new();

        let first = set.get_or_load(|| ResourceLoad::complete(vec![1, 2, 3]));
        let second =
            set.get_or_load(|| panic!("loader must not run again after a successful load"));

        assert!(Arc::ptr_eq(&first.resources, &second.resources));
        assert_eq!(set.load_count(), 1);
    }

    #[test]
    fn system_font_set_is_loaded_at_most_once() {
        let first = load_system_fonts();
        let loads_after_first = system_font_load_count();
        let second = load_system_fonts();

        if first.retryable {
            // No candidate font exists on this machine. The retry policy applies:
            // empty or partial sets must not have been cached.
            assert!(
                system_font_load_count() > loads_after_first,
                "an empty or partial font set must stay retryable"
            );
        } else {
            assert!(
                Arc::ptr_eq(&first.resources, &second.resources),
                "loaded fonts should be shared, not re-parsed"
            );
            assert_eq!(
                system_font_load_count(),
                loads_after_first,
                "a successful font load must not repeat"
            );
            assert_eq!(first.generation, second.generation);
        }
    }

    /// Memory and work of loading every face of the font set, then shaping a
    /// short string with each so its layout tables are read. Run alone, in a
    /// release build: it measures the whole process.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "measures this process"]
    fn memory_after_loading_the_font_set() {
        use crate::renderer::text::TextRequest;
        use crate::renderer::text_shaping::{TextShapingFont, shape_with_fonts};

        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        }
        // `rusage_info_v4` as words: 8 resident size, 9 phys_footprint, 31 instructions.
        let usage = || {
            let mut words = [0u64; 64];
            // SAFETY: flavor 4 writes a rusage_info_v4, far shorter than 64 words.
            let status =
                unsafe { proc_pid_rusage(std::process::id() as i32, 4, words.as_mut_ptr()) };
            assert_eq!(status, 0);
            (words[8], words[9], words[31])
        };
        let files: Vec<Arc<FontBytes>> = font_candidates()
            .filter_map(|(_, path)| read_font_file(&path).ok().map(Arc::new))
            .collect();
        let before = usage();
        let started = std::time::Instant::now();
        let mut fonts = Vec::new();
        for data in &files {
            let count = font_face_count("", data.as_slice()).unwrap_or(1);
            for index in 0..count {
                if let Some(font) = TextShapingFont::new("face", index, Arc::clone(data)) {
                    let plan = shape_with_fonts(
                        std::slice::from_ref(&font),
                        0,
                        TextRequest::new("Ag 文", 13.0, 400, None, 1.2),
                    );
                    std::hint::black_box(plan);
                    fonts.push(font);
                }
            }
        }
        let elapsed = started.elapsed();
        let after = usage();
        let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
        println!(
            "fontset faces={} instructions_m={:.2} ms={:.2} resident_mb=+{:.1} footprint_mb=+{:.2}",
            fonts.len(),
            (after.2 - before.2) as f64 / 1e6,
            elapsed.as_secs_f64() * 1e3,
            mb(after.0 - before.0),
            mb(after.1 - before.1),
        );
    }
}
