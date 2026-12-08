//! Renderer-owned resource lifecycle management.

use crate::core::geometry::Size;
use crate::renderer::primitives::PrimitiveKind;
use crate::renderer::text::{BaseDirection, FastMap, FontFeature, TextRequest};
use crate::renderer::text::hash::FastHasher;
use crate::{DecodedImage, ImageSource};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::error::Error;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};


mod image_cache;
pub use image_cache::{ImageResourceEntry, ImageResourceKey, RendererImageCache};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RendererResourceKind {
    Texture,
    Glyph,
    Image,
}

impl RendererResourceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Texture => "texture",
            Self::Glyph => "glyph",
            Self::Image => "image",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RendererResourceId(pub u32);

impl RendererResourceId {
    pub fn as_u32(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RendererResourceHandle {
    pub id: RendererResourceId,
    pub kind: RendererResourceKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RendererResourceError {
    InvalidResource {
        kind: RendererResourceKind,
        message: String,
    },
    MissingResource {
        kind: RendererResourceKind,
        id: u32,
    },
    UnsupportedResource {
        kind: RendererResourceKind,
        message: String,
    },
    ResourcePressure {
        kind: RendererResourceKind,
        requested_bytes: usize,
        max_bytes: usize,
        active_bytes: usize,
    },
}

impl RendererResourceError {
    pub fn invalid(kind: RendererResourceKind, message: impl Into<String>) -> Self {
        Self::InvalidResource {
            kind,
            message: message.into(),
        }
    }

    pub fn missing(kind: RendererResourceKind, id: u32) -> Self {
        Self::MissingResource { kind, id }
    }

    pub fn unsupported(kind: RendererResourceKind, message: impl Into<String>) -> Self {
        Self::UnsupportedResource {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> RendererResourceKind {
        match self {
            Self::InvalidResource { kind, .. }
            | Self::MissingResource { kind, .. }
            | Self::UnsupportedResource { kind, .. }
            | Self::ResourcePressure { kind, .. } => *kind,
        }
    }

    pub fn resource_id(&self) -> Option<u32> {
        match self {
            Self::MissingResource { id, .. } if *id != 0 => Some(*id),
            _ => None,
        }
    }

    pub fn is_pressure(&self) -> bool {
        matches!(self, Self::ResourcePressure { .. })
    }
}

impl fmt::Display for RendererResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidResource { kind, message } => {
                write!(f, "invalid {} resource: {message}", kind.name())
            }
            Self::MissingResource { kind, id } => {
                write!(f, "missing {} resource with id {id}", kind.name())
            }
            Self::UnsupportedResource { kind, message } => {
                write!(f, "unsupported {} resource: {message}", kind.name())
            }
            Self::ResourcePressure {
                kind,
                requested_bytes,
                max_bytes,
                active_bytes,
            } => write!(
                f,
                "{} resource pressure: requested {requested_bytes} bytes, max {max_bytes} bytes, active {active_bytes} bytes",
                kind.name()
            ),
        }
    }
}

impl Error for RendererResourceError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RendererResourceStats {
    pub kind: RendererResourceKind,
    pub live_entries: usize,
    pub live_bytes: usize,
    pub disposed_entries: usize,
    pub evicted_entries: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
    pub pressure_events: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RendererResourceLimits {
    pub texture_max_entries: usize,
    pub texture_max_bytes: usize,
    pub image_max_entries: usize,
    pub image_max_bytes: usize,
    pub glyph_max_entries: usize,
    pub glyph_max_bytes: usize,
}

impl RendererResourceLimits {
    pub const fn unbounded() -> Self {
        Self {
            texture_max_entries: usize::MAX,
            texture_max_bytes: usize::MAX,
            image_max_entries: usize::MAX,
            image_max_bytes: usize::MAX,
            glyph_max_entries: usize::MAX,
            glyph_max_bytes: usize::MAX,
        }
    }
}

impl Default for RendererResourceLimits {
    fn default() -> Self {
        Self::unbounded()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RendererDeviceDiagnostics {
    pub backend: String,
    pub device_name: String,
    pub is_headless: bool,
    pub unified_memory: Option<bool>,
    pub recommended_max_working_set_size: Option<u64>,
}

impl RendererDeviceDiagnostics {
    pub fn headless(backend: impl Into<String>) -> Self {
        Self {
            backend: backend.into(),
            device_name: String::from("headless"),
            is_headless: true,
            unified_memory: None,
            recommended_max_working_set_size: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RendererUnsupportedPrimitive {
    pub backend: String,
    pub primitive: PrimitiveKind,
    pub reason: String,
}

impl RendererUnsupportedPrimitive {
    pub fn new(
        backend: impl Into<String>,
        primitive: PrimitiveKind,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            backend: backend.into(),
            primitive,
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RendererDiagnostics {
    pub device: RendererDeviceDiagnostics,
    pub resources: Vec<RendererResourceStats>,
    pub unsupported_primitives: Vec<RendererUnsupportedPrimitive>,
    /// Font families text asked for that have no loaded face; that text was
    /// drawn in the default family.
    pub unknown_font_families: Vec<String>,
}

impl RendererDiagnostics {
    pub fn new(device: RendererDeviceDiagnostics, resources: Vec<RendererResourceStats>) -> Self {
        Self {
            device,
            resources,
            unsupported_primitives: Vec::new(),
            unknown_font_families: Vec::new(),
        }
    }

    pub fn headless(backend: impl Into<String>) -> Self {
        Self {
            device: RendererDeviceDiagnostics::headless(backend),
            resources: Vec::new(),
            unsupported_primitives: Vec::new(),
            unknown_font_families: Vec::new(),
        }
    }

    pub fn with_unsupported_primitives(
        mut self,
        unsupported_primitives: Vec<RendererUnsupportedPrimitive>,
    ) -> Self {
        self.unsupported_primitives = unsupported_primitives;
        self
    }

    pub fn with_unknown_font_families(mut self, families: Vec<String>) -> Self {
        self.unknown_font_families = families;
        self
    }

    pub fn resource(&self, kind: RendererResourceKind) -> Option<&RendererResourceStats> {
        self.resources.iter().find(|stats| stats.kind == kind)
    }

    pub fn unsupported_primitive(
        &self,
        primitive: PrimitiveKind,
    ) -> Option<&RendererUnsupportedPrimitive> {
        self.unsupported_primitives
            .iter()
            .find(|unsupported| unsupported.primitive == primitive)
    }

    pub fn total_live_entries(&self) -> usize {
        self.resources.iter().map(|stats| stats.live_entries).sum()
    }

    pub fn total_live_bytes(&self) -> usize {
        self.resources.iter().map(|stats| stats.live_bytes).sum()
    }

    pub fn total_pressure_events(&self) -> usize {
        self.resources
            .iter()
            .map(|stats| stats.pressure_events)
            .sum()
    }

    pub fn total_evicted_entries(&self) -> usize {
        self.resources
            .iter()
            .map(|stats| stats.evicted_entries)
            .sum()
    }

    pub fn total_cache_hits(&self) -> usize {
        self.resources.iter().map(|stats| stats.cache_hits).sum()
    }

    pub fn total_cache_misses(&self) -> usize {
        self.resources.iter().map(|stats| stats.cache_misses).sum()
    }
}

#[derive(Debug, Clone)]
pub struct RendererResourceAllocation<K> {
    pub handle: RendererResourceHandle,
    pub evicted: Vec<K>,
    pub reused: bool,
}

#[derive(Debug, Clone)]
struct RendererResourceRecord {
    handle: RendererResourceHandle,
    byte_size: usize,
    last_used: u64,
    active: bool,
}

#[derive(Debug, Clone)]
pub struct RendererResourceCache<K>
where
    K: Clone + Eq + Hash,
{
    kind: RendererResourceKind,
    max_entries: usize,
    max_bytes: usize,
    next_id: u32,
    tick: u64,
    live_bytes: usize,
    pressure_events: usize,
    disposed_entries: usize,
    evicted_entries: usize,
    cache_hits: usize,
    cache_misses: usize,
    entries: FastMap<K, RendererResourceRecord>,
}

impl<K> RendererResourceCache<K>
where
    K: Clone + Eq + Hash,
{
    pub fn new(kind: RendererResourceKind, max_entries: usize, max_bytes: usize) -> Self {
        Self {
            kind,
            max_entries,
            max_bytes,
            next_id: 1,
            tick: 0,
            live_bytes: 0,
            pressure_events: 0,
            disposed_entries: 0,
            evicted_entries: 0,
            cache_hits: 0,
            cache_misses: 0,
            entries: FastMap::default(),
        }
    }

    pub fn unbounded(kind: RendererResourceKind) -> Self {
        Self::new(kind, usize::MAX, usize::MAX)
    }

    pub fn begin_frame(&mut self) {
        for record in self.entries.values_mut() {
            record.active = false;
        }
    }

    pub fn clear(&mut self) {
        self.disposed_entries += self.entries.len();
        self.entries.clear();
        self.live_bytes = 0;
    }

    pub fn resolve(
        &mut self,
        key: K,
        byte_size: usize,
    ) -> Result<RendererResourceAllocation<K>, RendererResourceError> {
        if byte_size == 0 {
            return Err(RendererResourceError::invalid(
                self.kind,
                "resource byte size must be greater than zero",
            ));
        }

        self.tick += 1;
        if let Some(record) = self.entries.get_mut(&key) {
            self.cache_hits += 1;
            record.last_used = self.tick;
            record.active = true;
            return Ok(RendererResourceAllocation {
                handle: record.handle,
                evicted: Vec::new(),
                reused: true,
            });
        }

        self.cache_misses += 1;
        let evicted = self.make_room_for(byte_size)?;
        let handle = RendererResourceHandle {
            id: RendererResourceId(self.next_id),
            kind: self.kind,
        };
        self.next_id += 1;
        self.live_bytes += byte_size;
        self.entries.insert(
            key,
            RendererResourceRecord {
                handle,
                byte_size,
                last_used: self.tick,
                active: true,
            },
        );

        Ok(RendererResourceAllocation {
            handle,
            evicted,
            reused: false,
        })
    }

    pub fn dispose(&mut self, key: &K) -> Result<RendererResourceHandle, RendererResourceError> {
        let record = self
            .entries
            .remove(key)
            .ok_or_else(|| RendererResourceError::missing(self.kind, 0))?;
        self.live_bytes = self.live_bytes.saturating_sub(record.byte_size);
        self.disposed_entries += 1;
        Ok(record.handle)
    }

    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    pub fn stats(&self) -> RendererResourceStats {
        RendererResourceStats {
            kind: self.kind,
            live_entries: self.entries.len(),
            live_bytes: self.live_bytes,
            disposed_entries: self.disposed_entries,
            evicted_entries: self.evicted_entries,
            cache_hits: self.cache_hits,
            cache_misses: self.cache_misses,
            pressure_events: self.pressure_events,
        }
    }

    fn make_room_for(&mut self, byte_size: usize) -> Result<Vec<K>, RendererResourceError> {
        if self.max_entries == 0 || byte_size > self.max_bytes {
            self.pressure_events += 1;
            return Err(self.pressure_error(byte_size));
        }

        // Check feasibility before evicting: callers only receive eviction keys
        // on success, so an error must preserve every existing allocation.
        if self.entries.len() >= self.max_entries || self.live_bytes > self.max_bytes - byte_size {
            let (active_entries, active_bytes) = self
                .entries
                .values()
                .filter(|record| record.active)
                .fold((0, 0), |(count, bytes), record| {
                    (count + 1, bytes + record.byte_size)
                });
            if active_entries >= self.max_entries || active_bytes > self.max_bytes - byte_size {
                self.pressure_events += 1;
                return Err(self.pressure_error(byte_size));
            }
        }
        let mut evicted = Vec::new();
        while self.entries.len() >= self.max_entries || self.live_bytes > self.max_bytes - byte_size
        {
            let Some(key) = self.next_evictable_key() else {
                self.pressure_events += 1;
                return Err(self.pressure_error(byte_size));
            };

            let record = match self.entries.remove(&key) {
                Some(record) => record,
                None => {
                    self.pressure_events += 1;
                    return Err(RendererResourceError::missing(self.kind, 0));
                }
            };
            self.live_bytes = self.live_bytes.saturating_sub(record.byte_size);
            self.disposed_entries += 1;
            self.evicted_entries += 1;
            evicted.push(key);
        }
        Ok(evicted)
    }

    fn next_evictable_key(&self) -> Option<K> {
        self.entries
            .iter()
            .filter(|(_, record)| !record.active)
            .min_by_key(|(_, record)| record.last_used)
            .map(|(key, _)| key.clone())
    }

    fn pressure_error(&self, requested_bytes: usize) -> RendererResourceError {
        let active_bytes = self
            .entries
            .values()
            .filter(|record| record.active)
            .map(|record| record.byte_size)
            .sum();
        RendererResourceError::ResourcePressure {
            kind: self.kind,
            requested_bytes,
            max_bytes: self.max_bytes,
            active_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GlyphResourceKey {
    content: String,
    size_bits: u32,
    weight: u16,
    family: Option<String>,
    line_height_bits: u32,
    direction: BaseDirection,
    font_features: Vec<FontFeature>,
}

impl GlyphResourceKey {
    pub fn new(
        content: impl Into<String>,
        font_size: f32,
        weight: u16,
        family: Option<&str>,
        line_height: f32,
    ) -> Self {
        Self {
            content: content.into(),
            size_bits: font_size.to_bits(),
            weight,
            family: family.map(str::to_string),
            line_height_bits: line_height.to_bits(),
            direction: BaseDirection::Auto,
            font_features: Vec::new(),
        }
    }

    /// The key of the same text laid out at the paragraph level `direction` gives.
    pub fn with_direction(self, direction: BaseDirection) -> Self {
        Self { direction, ..self }
    }

    /// The key of the same text shaped with `font_features`.
    pub fn with_font_features(self, font_features: &[FontFeature]) -> Self {
        let font_features = font_features.to_vec();
        Self {
            font_features,
            ..self
        }
    }

    #[inline]
    pub(crate) fn matches_request(&self, request: &TextRequest<'_>) -> bool {
        self.size_bits == request.font_size.to_bits()
            && self.weight == request.font_weight
            && self.line_height_bits == request.line_height.to_bits()
            && self.direction == request.direction
            && self.family.as_deref() == request.font_family
            && self.font_features.as_slice() == request.font_features
            && self.content == request.content
    }

    #[inline]
    pub(crate) fn fast_hash(&self) -> u64 {
        let mut hasher = FastHasher::default();
        self.content.as_str().hash(&mut hasher);
        self.size_bits.hash(&mut hasher);
        self.weight.hash(&mut hasher);
        self.family.as_deref().hash(&mut hasher);
        self.line_height_bits.hash(&mut hasher);
        self.direction.hash(&mut hasher);
        self.font_features.as_slice().hash(&mut hasher);
        hasher.finish()
    }

    #[inline]
    pub(crate) fn hash_request(request: &TextRequest<'_>) -> u64 {
        let mut hasher = FastHasher::default();
        request.content.hash(&mut hasher);
        request.font_size.to_bits().hash(&mut hasher);
        request.font_weight.hash(&mut hasher);
        request.font_family.hash(&mut hasher);
        request.line_height.to_bits().hash(&mut hasher);
        request.direction.hash(&mut hasher);
        request.font_features.hash(&mut hasher);
        hasher.finish()
    }
}
