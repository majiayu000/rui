//! Image resource keys, pixel loading, and bounded image cache.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ImageResourceKey {
    File(String),
    Data {
        hash: u64,
        width: u32,
        height: u32,
    },
    /// A [`crate::DecodedImage`], by its id.
    Decoded(u64),
}

impl ImageResourceKey {
    pub fn from_source(source: &ImageSource) -> Result<Self, RendererResourceError> {
        match source {
            ImageSource::File(path) => Ok(Self::File(path.clone())),
            ImageSource::Data {
                data,
                width,
                height,
            } => {
                let expected_len = (*width as usize)
                    .checked_mul(*height as usize)
                    .and_then(|pixels| pixels.checked_mul(4))
                    .filter(|bytes| *bytes > 0)
                    .ok_or_else(|| {
                        RendererResourceError::invalid(
                            RendererResourceKind::Image,
                            "RGBA dimensions must be nonzero and fit in addressable memory",
                        )
                    })?;
                if data.len() != expected_len {
                    return Err(RendererResourceError::invalid(
                        RendererResourceKind::Image,
                        format!("expected {expected_len} RGBA bytes, got {}", data.len()),
                    ));
                }
                let mut hasher = DefaultHasher::new();
                data.hash(&mut hasher);
                Ok(Self::Data {
                    hash: hasher.finish(),
                    width: *width,
                    height: *height,
                })
            }
            ImageSource::Texture(id) => Err(RendererResourceError::unsupported(
                RendererResourceKind::Image,
                format!("external texture {id} is resolved by the renderer backend"),
            )),
            ImageSource::Decoded(image) => Ok(Self::Decoded(image.id())),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImageResourceEntry {
    pub handle: RendererResourceHandle,
    pub size: Size,
    pub pixels: Arc<[u8]>,
}

impl ImageResourceEntry {
    pub fn byte_size(&self) -> usize {
        self.pixels.len()
    }
}

pub struct RendererImageCache {
    resources: RendererResourceCache<ImageResourceKey>,
    entries: HashMap<ImageResourceKey, Arc<ImageResourceEntry>>,
    /// Decoded images drawn, released once nothing else holds them.
    decoded: HashMap<ImageResourceKey, Weak<DecodedImage>>,
}

impl RendererImageCache {
    pub fn new() -> Self {
        Self {
            resources: RendererResourceCache::unbounded(RendererResourceKind::Image),
            entries: HashMap::new(),
            decoded: HashMap::new(),
        }
    }

    pub fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            resources: RendererResourceCache::new(
                RendererResourceKind::Image,
                max_entries,
                max_bytes,
            ),
            entries: HashMap::new(),
            decoded: HashMap::new(),
        }
    }

    pub fn begin_frame(&mut self) {
        self.resources.begin_frame();
    }

    pub fn resolve(
        &mut self,
        source: &ImageSource,
    ) -> Result<Arc<ImageResourceEntry>, RendererResourceError> {
        let key = ImageResourceKey::from_source(source)?;
        if let Some(entry) = self.entries.get(&key).cloned() {
            let allocation = self.resources.resolve(key.clone(), entry.byte_size())?;
            self.drop_evicted(allocation.evicted);
            return Ok(entry);
        }

        let (size, pixels) = load_image_pixels(source)?;
        let byte_size = pixels.len();
        if let ImageSource::Decoded(image) = source {
            self.decoded.insert(key.clone(), Arc::downgrade(image));
        }
        let allocation = self.resources.resolve(key.clone(), byte_size)?;
        self.drop_evicted(allocation.evicted);

        let entry = Arc::new(ImageResourceEntry {
            handle: allocation.handle,
            size,
            pixels,
        });
        self.entries.insert(key, entry.clone());
        Ok(entry)
    }

    pub fn dispose(
        &mut self,
        key: &ImageResourceKey,
    ) -> Result<RendererResourceHandle, RendererResourceError> {
        self.entries.remove(key);
        self.resources.dispose(key)
    }

    pub fn stats(&self) -> RendererResourceStats {
        self.resources.stats()
    }

    /// Dispose of decoded images that no element or scene holds any more, and
    /// return their handles so the backend drops their textures.
    pub fn release_dropped(
        &mut self,
    ) -> Result<Vec<RendererResourceHandle>, RendererResourceError> {
        let dropped: Vec<ImageResourceKey> = self
            .decoded
            .iter()
            .filter(|(_, image)| image.strong_count() == 0)
            .map(|(key, _)| key.clone())
            .collect();
        let mut released = Vec::new();
        for key in dropped {
            self.decoded.remove(&key);
            // Unless the budget evicted it already.
            if self.entries.contains_key(&key) {
                released.push(self.dispose(&key)?);
            }
        }
        Ok(released)
    }

    fn drop_evicted(&mut self, evicted: Vec<ImageResourceKey>) {
        for key in evicted {
            self.entries.remove(&key);
        }
    }
}

impl Default for RendererImageCache {
    fn default() -> Self {
        Self::new()
    }
}

fn load_image_pixels(source: &ImageSource) -> Result<(Size, Arc<[u8]>), RendererResourceError> {
    match source {
        ImageSource::File(path) => {
            let image = image::open(path).map_err(|err| {
                RendererResourceError::invalid(
                    RendererResourceKind::Image,
                    format!("failed to load image {path}: {err}"),
                )
            })?;
            let rgba = image.to_rgba8();
            let (width, height) = rgba.dimensions();
            Ok((
                Size::new(width as f32, height as f32),
                rgba.into_raw().into(),
            ))
        }
        ImageSource::Data {
            data,
            width,
            height,
        } => Ok((
            Size::new(*width as f32, *height as f32),
            data.as_slice().into(),
        )),
        ImageSource::Decoded(image) => Ok((
            Size::new(image.width() as f32, image.height() as f32),
            Arc::clone(image.pixels()),
        )),
        ImageSource::Texture(_) => {
            let _ = ImageResourceKey::from_source(source)?;
            Err(RendererResourceError::invalid(
                RendererResourceKind::Image,
                "unreachable image source state",
            ))
        }
    }
}

