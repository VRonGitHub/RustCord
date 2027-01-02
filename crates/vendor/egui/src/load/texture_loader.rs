use super::{
    BytesLoader, Context, HashMap, ImagePoll, Mutex, SizeHint, SizedTexture, TextureHandle,
    TextureLoadResult, TextureLoader, TextureOptions, TexturePoll,
};

/// RustCord: the size an SVG's texture was drawn in. (Other pictures have one
/// texture, whatever size is asked for.)
struct Drawn {
    hint: SizeHint,
    handle: TextureHandle,
    /// When it was made and last asked for, in seconds.
    made: f64,
    used: f64,
}

/// An SVG that got this many new sizes within [`SETTLE`] seconds is growing or
/// shrinking: until it rests, the texture nearest in size does.
const QUICK: usize = 2;
const SETTLE: f64 = 0.3;
/// Sizes of one SVG kept in memory.
const SIZES: usize = 8;

/// The longer side a hint asks for.
fn side(hint: SizeHint) -> u32 {
    match hint {
        SizeHint::Size(w, h) => w.max(h),
        SizeHint::Width(n) | SizeHint::Height(n) => n,
        SizeHint::Scale(_) => u32::MAX,
    }
}

/// Which of `sizes` to show for `hint` at `now`. None: draw it in that size.
fn pick(sizes: &[Drawn], hint: SizeHint, now: f64) -> Option<usize> {
    if let Some(exact) = sizes.iter().position(|d| d.hint == hint) {
        return Some(exact);
    }
    if sizes.iter().filter(|d| now - d.made < SETTLE).count() < QUICK {
        return None;
    }
    // The smallest that is big enough, else the biggest.
    let wanted = side(hint);
    let enough = (0..sizes.len()).filter(|i| side(sizes[*i].hint) >= wanted).min_by_key(|i| side(sizes[*i].hint));
    enough.or_else(|| (0..sizes.len()).max_by_key(|i| side(sizes[*i].hint)))
}

#[derive(Default)]
pub struct DefaultTextureLoader {
    cache: Mutex<HashMap<(String, TextureOptions), Vec<Drawn>>>,
}

impl TextureLoader for DefaultTextureLoader {
    fn id(&self) -> &str {
        crate::generate_loader_id!(DefaultTextureLoader)
    }

    fn load(
        &self,
        ctx: &Context,
        uri: &str,
        texture_options: TextureOptions,
        size_hint: SizeHint,
    ) -> TextureLoadResult {
        // RustCord: an SVG shown small first and large later was the small
        // texture stretched, and blurry. It has a texture for each size.
        let svg = uri.ends_with(".svg");
        let (now, hint) = if svg { (ctx.input(|i| i.time), size_hint) } else { (0.0, SizeHint::default()) };
        let mut cache = self.cache.lock();
        let key = (uri.to_owned(), texture_options);
        let sizes = cache.get_mut(&key);
        if let Some((sizes, at)) = sizes.and_then(|s| pick(s, hint, now).map(|at| (s, at))) {
            let drawn = &mut sizes[at];
            drawn.used = now;
            if drawn.hint != hint {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(SETTLE));
            }
            let texture = SizedTexture::from_handle(&drawn.handle);
            Ok(TexturePoll::Ready { texture })
        } else {
            match ctx.try_load_image(uri, size_hint)? {
                ImagePoll::Pending { size } => Ok(TexturePoll::Pending { size }),
                ImagePoll::Ready { image } => {
                    let handle = ctx.load_texture(uri, image, texture_options);
                    let texture = SizedTexture::from_handle(&handle);
                    let sizes = cache.entry(key).or_default();
                    if sizes.len() >= SIZES {
                        let oldest = (0..sizes.len()).min_by(|a, b| sizes[*a].used.total_cmp(&sizes[*b].used));
                        oldest.map(|i| sizes.swap_remove(i));
                    }
                    sizes.push(Drawn { hint, handle, made: now, used: now });
                    let reduce_texture_memory = ctx.options(|o| o.reduce_texture_memory);
                    if reduce_texture_memory {
                        let loaders = ctx.loaders();
                        loaders.include.forget(uri);
                        for loader in loaders.bytes.lock().iter().rev() {
                            loader.forget(uri);
                        }
                        for loader in loaders.image.lock().iter().rev() {
                            loader.forget(uri);
                        }
                    }
                    Ok(TexturePoll::Ready { texture })
                }
            }
        }
    }

    fn forget(&self, uri: &str) {
        #[cfg(feature = "log")]
        log::trace!("forget {uri:?}");

        self.cache.lock().retain(|(u, _), _| u != uri);
    }

    fn forget_all(&self) {
        #[cfg(feature = "log")]
        log::trace!("forget all");

        self.cache.lock().clear();
    }

    fn end_pass(&self, _: usize) {}

    fn byte_size(&self) -> usize {
        self.cache
            .lock()
            .values()
            .flatten()
            .map(|drawn| drawn.handle.byte_size())
            .sum()
    }
}
