use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use base64::Engine;
use parking_lot::Mutex;
use sonicterm_render_model::InlineImage;
use sonicterm_types::ResourceAmount;
use sonicterm_vt::vt::{MediaEvent, MediaProtocol};

static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(1);

/// Side of the largest square *source* image the decoder will start on.
///
/// A preflight rejection bound, not a retention bound. Its square is the pixel
/// budget read from the encoded header, which bounds the decode allocation
/// (16 MiB of RGBA); what survives decode is bounded by
/// [`MAX_INLINE_IMAGE_RENDER_SIDE`] below, which is smaller. The distance
/// between them is deliberate: a source larger than the rendered cap is
/// downscaled rather than refused, so an oversized image still renders.
const MAX_INLINE_IMAGE_DECODE_BUDGET_SIDE: u32 = 2048;
const MAX_INLINE_IMAGE_DECODE_PIXELS: u64 =
    MAX_INLINE_IMAGE_DECODE_BUDGET_SIDE as u64 * MAX_INLINE_IMAGE_DECODE_BUDGET_SIDE as u64;

/// Largest single side a source image may declare.
///
/// Only stops degenerate shapes: the pixel budget above is the memory bound,
/// so a tall diagram or screenshot inside the budget decodes and is downscaled
/// with its aspect ratio kept.
const MAX_INLINE_IMAGE_DECODE_SIDE: u32 = 8192;

/// Largest side an image can occupy *after* decode, and so the side that
/// bounds every retained buffer.
///
/// Both decoders reduce to this: the base64 path resizes anything larger, and
/// the Sixel path rasterises into a buffer of exactly this side and clips
/// beyond it. Named once and shared by both because it was previously written
/// as two independent literals — one per decoder — which is a bound that can
/// drift on one path while the constant derived from it keeps describing the
/// other.
const MAX_INLINE_IMAGE_RENDER_SIDE: u32 = 1024;
const MAX_RETAINED_INLINE_IMAGES: usize = 128;
pub(super) const MAX_RETAINED_INLINE_IMAGE_BYTES: usize = 64 * 1024 * 1024;

// Ordering: NEXT_IMAGE_ID uses Relaxed; it only hands out distinct InlineImage
// ids and publishes no other data.
pub(super) fn decode_inline_image(event: &MediaEvent) -> Result<InlineImage, KittyError> {
    let mut kitty = None;
    let (width, height, bgra) = match event.protocol {
        MediaProtocol::Iterm2File => decode_base64_image(&event.data).ok_or(KittyError::Invalid)?,
        MediaProtocol::Kitty => {
            // Kitty may downscale, so carry the materialized source extent to the locked store.
            let (pixels, source_px) = media_kitty::decode_kitty_pixels(event)?;
            kitty = Some(sonicterm_render_model::KittyTag {
                image_id: 0,
                image_number: 0,
                placement_id: 0,
                show: sonicterm_render_model::KittyShow::Upload,
                source_px,
                source_rect: [0, 0, source_px.0, source_px.1],
            });
            pixels
        }
        MediaProtocol::Sixel => decode_sixel(&event.data).ok_or(KittyError::Invalid)?,
    };

    Ok(InlineImage {
        id: NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed),
        row: event.row,
        col: event.col,
        scroll_mark: event.scroll_mark,
        width,
        height,
        bgra: Arc::from(bgra),
        kitty,
    })
}

fn decode_base64_image(encoded: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    decode_encoded_image(&bytes, None)
}

/// Decode materialized image bytes, guessing its format unless `format` names it.
///
/// Kitty's `f=100` names PNG, so a payload that is not PNG is refused rather than decoded as
/// whatever format its bytes happen to resemble.
fn decode_encoded_image(
    bytes: &[u8],
    format: Option<image::ImageFormat>,
) -> Option<(u32, u32, Vec<u8>)> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    // A named format is set; otherwise the protocol names none and the decoder guesses from the bytes.
    match format {
        Some(format) => reader.set_format(format),
        None => reader = reader.with_guessed_format().ok()?,
    }
    let (encoded_width, encoded_height) = reader.into_dimensions().ok()?;
    if !inline_image_decode_dimensions_allowed(encoded_width, encoded_height) {
        // When: inline_image_decode_dimensions_allowed refuses encoded_width by
        // encoded_height, the image is rejected before decode allocates pixels.
        tracing::warn!(
            encoded_width,
            encoded_height,
            "inline image rejected before decode: dimensions exceed memory limit"
        );
        return None;
    }
    // Without a named format, the same guess the dimension read made decodes the pixels.
    let image = match format {
        Some(format) => image::load_from_memory_with_format(bytes, format).ok()?,
        None => image::load_from_memory(bytes).ok()?,
    };
    rgba_to_retained_bgra(image)
}

/// Downscale `image` to the rendered cap and convert it to premultiplied BGRA.
///
/// Every decoder that produces an [`image::DynamicImage`] ends here, so each one is held to
/// [`MAX_INLINE_IMAGE_RENDER_SIDE`] and the single-image retention bound it implies.
fn rgba_to_retained_bgra(mut image: image::DynamicImage) -> Option<(u32, u32, Vec<u8>)> {
    if image.width() > MAX_INLINE_IMAGE_RENDER_SIDE || image.height() > MAX_INLINE_IMAGE_RENDER_SIDE
    {
        image = image.resize(
            MAX_INLINE_IMAGE_RENDER_SIDE,
            MAX_INLINE_IMAGE_RENDER_SIDE,
            image::imageops::FilterType::Lanczos3,
        );
    }
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        // When: width or height decodes to zero there is no pixel data to
        // retain, so the image is dropped rather than stored as an empty buffer.
        return None;
    }

    // Move owned RGBA8 storage. ImageBuffer permits trailing bytes, but only the
    // rendered pixels belong in the shared slice and its retention charge.
    let mut bgra = image.into_rgba8().into_raw();
    bgra.truncate(width as usize * height as usize * 4);
    for pixel in bgra.as_chunks_mut::<4>().0 {
        let [red, green, blue, alpha_byte] = *pixel;
        let alpha = u16::from(alpha_byte);
        let premul = |channel: u8| ((u16::from(channel) * alpha + 127) / 255) as u8;
        *pixel = [premul(blue), premul(green), premul(red), alpha_byte];
    }

    Some((width, height, bgra))
}

fn inline_image_decode_dimensions_allowed(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= MAX_INLINE_IMAGE_DECODE_SIDE
        && height <= MAX_INLINE_IMAGE_DECODE_SIDE
        && u64::from(width)
            .checked_mul(u64::from(height))
            .is_some_and(|pixels| pixels <= MAX_INLINE_IMAGE_DECODE_PIXELS)
}

/// Process-wide ceiling on decoded inline media across every pane.
///
/// Panes own their image vectors independently, so a fixed per-pane cap
/// composes without a bound above it: at the original 64 MiB per pane, twenty
/// panes retained 1.2 GiB with every pane individually compliant. That
/// composition, not any single unbounded buffer, is the shape behind the
/// reported multi-gigabyte growth.
///
/// A pane's actual budget is [`InlineMediaPool::pane_budget`] — this ceiling
/// divided by the pool's live pane count — so the per-pane and process bounds
/// are one bound rather than two independent constants that happened to
/// multiply out to exactly this figure. Production panes all charge
/// [`InlineMediaPool::process_default`], so the ceiling is process-wide.
pub(super) const MAX_PROCESS_INLINE_MEDIA_BYTES: usize = 256 * 1024 * 1024;

/// Largest decoded image the retention path can be asked to hold.
///
/// Derived from [`MAX_INLINE_IMAGE_RENDER_SIDE`] — the cap on what survives
/// decode — and not from the preflight cap, which is larger and bounds
/// something else. The preflight gate gets to decide whether decoding starts;
/// it does not decide what is retained, because both decoders reduce to the
/// rendered side below it. Deriving this from the preflight side described a
/// resize that runs before anything reaches retention, and overstated the
/// figure by the square of the ratio between the two sides.
///
/// Measured rather than asserted: driving a budget-sized PNG through the Kitty
/// and iTerm2 paths, and a Sixel payload addressing 4096x4096, each retains
/// exactly this many bytes.
pub(super) const MAX_SINGLE_INLINE_IMAGE_BYTES: usize =
    MAX_INLINE_IMAGE_RENDER_SIDE as usize * MAX_INLINE_IMAGE_RENDER_SIDE as usize * 4;

/// Smallest budget a pane is guaranteed regardless of how many panes exist.
///
/// A fair share alone would shrink toward zero as panes multiply, and a pane
/// with a budget below one image renders nothing — the failure this floor
/// exists to prevent.
///
/// Sized to hold one whole image at [`MAX_SINGLE_INLINE_IMAGE_BYTES`], which
/// is the largest any decoder produces. The two figures are therefore equal,
/// and the assertion below keeps them that way: a pane's guaranteed budget
/// must cover the largest single image, or the guarantee does not hold for the
/// case it exists to cover.
pub(super) const MIN_PANE_INLINE_MEDIA_BYTES: usize = 4 * 1024 * 1024;

/// The floor must hold the largest decodable image whole.
///
/// If the rendered side grows without this floor growing with it, a pane's
/// guaranteed budget would no longer fit one image, and the residual bound
/// below — which is stated as the floor — would understate what a pane can
/// legitimately retain. Failing at compile time is the point: the two are
/// derived from different places and nothing else ties them together.
const _: () = assert!(
    MIN_PANE_INLINE_MEDIA_BYTES >= MAX_SINGLE_INLINE_IMAGE_BYTES,
    "the per-pane floor must hold one whole image at the rendered cap"
);

/// Worst-case bytes one pane retains under process pressure.
///
/// Trimming reduces a pane to its most recent image and no further, so a pane
/// can sit above its budget by at most one image. Since the floor is sized to
/// hold the largest such image whole, the floor *is* that worst case — there
/// is no second, larger term to take a maximum against.
#[must_use]
pub(super) const fn max_pane_residual_bytes() -> usize {
    MIN_PANE_INLINE_MEDIA_BYTES
}

/// Decoded inline-media accounting for every pane charged to one pool.
///
/// Production panes all charge [`InlineMediaPool::process_default`], so
/// [`MAX_PROCESS_INLINE_MEDIA_BYTES`] bounds every pane in the process
/// together. A test that measures budgets or totals creates its own pool with
/// [`InlineMediaPool::new`], so panes that sibling tests create cannot change
/// what it observes.
#[derive(Debug)]
pub(crate) struct InlineMediaPool {
    /// Live decoded inline-media bytes summed over every pane charged here.
    total_bytes: AtomicUsize,
    /// Live pane charges, used to divide the ceiling fairly.
    live_charges: AtomicUsize,
}

impl InlineMediaPool {
    /// Create an empty pool bounded by the production ceiling.
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self { total_bytes: AtomicUsize::new(0), live_charges: AtomicUsize::new(0) })
    }

    /// The pool every production pane charges.
    ///
    /// One shared pool is what makes [`MAX_PROCESS_INLINE_MEDIA_BYTES`] a
    /// process-wide ceiling.
    pub(crate) fn process_default() -> Arc<Self> {
        static PROCESS_DEFAULT: OnceLock<Arc<InlineMediaPool>> = OnceLock::new();
        Arc::clone(PROCESS_DEFAULT.get_or_init(Self::new))
    }

    /// Live decoded inline-media bytes charged to this pool.
    // Ordering: total_bytes is read with Acquire so the total seen here
    // reflects the AcqRel updates that published it.
    #[must_use]
    pub(crate) fn bytes(&self) -> usize {
        self.total_bytes.load(Ordering::Acquire)
    }

    /// Live pane charges held against this pool.
    // Ordering: live_charges is read with Acquire, pairing with the AcqRel
    // updates that add and remove pane charges.
    #[must_use]
    pub(crate) fn live_charges(&self) -> usize {
        self.live_charges.load(Ordering::Acquire)
    }

    /// One pane's share of this pool's ceiling.
    ///
    /// The per-pane and process ceilings were originally independent constants,
    /// and 256 MiB ÷ 64 MiB is exactly 4 — so four panes at their own cap
    /// saturated the process ceiling precisely, and a fifth pane could evict every
    /// image it decoded, down to empty, without ever satisfying a condition that
    /// depends on bytes it does not own. The pane the user was actively looking at
    /// rendered nothing while idle panes they could not see held the entire
    /// budget.
    ///
    /// Dividing the ceiling by the live pane count makes the two bounds one bound.
    /// N panes at `ceiling / N` sum to the ceiling by construction, so no pane has
    /// to evict on another's behalf and the pathological loop cannot arise.
    #[must_use]
    pub(crate) fn pane_budget(&self) -> usize {
        let live = self.live_charges().max(1);
        // `clamp` cannot panic: the floor is 4 MiB and the ceiling 64 MiB, both
        // compile-time constants with floor < ceiling.
        (MAX_PROCESS_INLINE_MEDIA_BYTES / live)
            .clamp(MIN_PANE_INLINE_MEDIA_BYTES, MAX_RETAINED_INLINE_IMAGE_BYTES)
    }

    /// Create a charge handle for a new pane in this pool.
    // Ordering: live_charges uses AcqRel so this increment is ordered against
    // the Drop decrement that returns the same pane's slot.
    pub(crate) fn new_charge(self: &Arc<Self>) -> SharedInlineMediaCharge {
        self.live_charges.fetch_add(1, Ordering::AcqRel);
        Arc::new(Mutex::new(InlineMediaCharge { pool: Arc::clone(self), bytes: 0 }))
    }
}

/// Releases a pane's inline-media charge when the pane's image store drops.
///
/// The charge is returned by `Drop` rather than by the code that removes a
/// pane. Panes are torn down at roughly ten call sites across four modules and
/// move between windows during tab tear-out; a decrement that each of those
/// has to remember is a decrement that will eventually be forgotten, and the
/// counter would ratchet upward until inline media stopped rendering
/// process-wide. Tying it to the allocation's own lifetime means there is no
/// site to forget.
///
/// Co-owned by the VT worker and the pane, because their lifetimes differ. A
/// shell exiting ends the worker while the pane stays on screen with its
/// scrollback and images intact, so a charge held only by the worker would be
/// returned while every pixel it accounted for is still retained — an
/// undercount that lets other panes past the true ceiling.
///
/// The charge holds its pool, so the pool follows the pane through tab
/// transfer, tear-out, rollback, and window adoption, and outlives the `App`
/// while a worker still holds the charge.
#[derive(Debug)]
pub(crate) struct InlineMediaCharge {
    /// Pool this charge counts against.
    pool: Arc<InlineMediaPool>,
    bytes: usize,
}

/// Shared handle to a pane's charge, held by both the VT worker and the pane.
pub(crate) type SharedInlineMediaCharge = Arc<Mutex<InlineMediaCharge>>;

impl InlineMediaCharge {
    /// Set this pane's charge to `bytes`, applying the difference to its
    /// pool's total.
    // Ordering: total_bytes uses AcqRel so each pane's delta is ordered against
    // every other pane's and the running total stays exact.
    fn set(&mut self, bytes: usize) {
        if bytes >= self.bytes {
            self.pool.total_bytes.fetch_add(bytes - self.bytes, Ordering::AcqRel);
        } else {
            // When: bytes falls below the previous charge the difference is
            // subtracted instead, keeping the total equal to the live sum.
            self.pool.total_bytes.fetch_sub(self.bytes - bytes, Ordering::AcqRel);
        }
        self.bytes = bytes;
    }

    /// Pool this charge counts against.
    #[cfg(test)]
    pub(crate) fn pool(&self) -> &Arc<InlineMediaPool> {
        &self.pool
    }
}

// Lifecycle: dropping InlineMediaCharge returns this pane's bytes to its pool's
// total_bytes and releases its live_charges slot.
impl Drop for InlineMediaCharge {
    // Ordering: total_bytes and live_charges both use AcqRel so the bytes and
    // the slot are returned as one ordered pair.
    fn drop(&mut self) {
        self.pool.total_bytes.fetch_sub(self.bytes, Ordering::AcqRel);
        self.pool.live_charges.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Trim one pane's retained inline media to its share of the process ceiling, returning the
/// evicted images for the caller to drop.
///
/// Eviction is always from the calling pane. Evicting another pane's images to
/// make room would make one busy pane blank out its neighbours, and two panes
/// under pressure would evict each other every frame.
///
/// The budget is [`InlineMediaPool::pane_budget`]: the pool's ceiling divided by its live pane
/// count, so a pane's own budget is always reachable by trimming itself and no pane evicts on
/// another's behalf.
///
/// The return value is the point: freeing the evicted pixel buffers is an allocator call per
/// buffer, and this runs with the pane's image store locked while the render path waits on that
/// same lock. The caller drops them after releasing it.
#[must_use = "the evicted images must be dropped after releasing the image \
              lock, or a multi-millisecond allocator pause lands on the frame"]
pub(super) fn trim_inline_images_charged(
    images: &mut impl ImageList,
    charge: &SharedInlineMediaCharge,
) -> Vec<InlineImage> {
    let pool = Arc::clone(&charge.lock().pool);
    let budget = if pool.bytes() > MAX_PROCESS_INLINE_MEDIA_BYTES {
        // Over the ceiling: trim to the floor, not to a fair share.
        //
        // A fair share alone does not converge, because only a pane that is *decoding* re-trims.
        // Panes created earlier keep the larger budget they were admitted under and never revisit
        // it while idle, so the total grows with the pane count. Trimming to the floor under
        // pressure means every decode while over the ceiling returns memory instead of merely
        // capping the newcomer.
        //
        // The residual is irreducible: every pane renders at least its newest image, so N panes
        // cost at least N x the floor. That is a bound that can be stated, rather than a curve.
        MIN_PANE_INLINE_MEDIA_BYTES
    } else {
        // When: pool bytes sit under MAX_PROCESS_INLINE_MEDIA_BYTES, so each
        // pane trims to its fair share of the pool.
        pool.pane_budget()
    };
    // Use the plan's totals for charging and reporting without recounting the retained entries.
    let plan = TrimPlan::new(images.view(), budget);
    let evicted = plan.take(images);

    // A pane is never trimmed below its most recent image, so a pane holding
    // one image at the rendered cap legitimately sits above `budget`. Anything
    // beyond that is not the residual — it is a trim that failed to run.
    debug_assert!(
        plan.after.bytes <= budget.max(max_pane_residual_bytes()),
        "a trimmed pane retained {} bytes, above both its {budget}-byte budget and the \
         {}-byte single-image residual",
        plan.after.bytes,
        max_pane_residual_bytes()
    );

    // Charge exactly what the reporting seam reports, so the figure the governor would see and the
    // figure enforced here cannot drift apart. Charged even when nothing is evicted: an append or
    // a kitty delete before this call may have changed what the pane holds.
    charge.lock().set(plan.after.bytes);

    if plan.after.items < plan.before.items {
        tracing::warn!(
            target: "memory",
            evicted_images = plan.before.items - plan.after.items,
            evicted_bytes = plan.before.bytes.saturating_sub(plan.after.bytes),
            pane_retained_bytes = plan.after.bytes,
            pane_budget_bytes = budget,
            live_panes = pool.live_charges(),
            process_retained_bytes = pool.bytes(),
            ceiling = MAX_PROCESS_INLINE_MEDIA_BYTES,
            "inline media evicted to hold the process-wide ceiling"
        );
    }
    evicted
}

/// Trim a VT worker's staging vector to what its pane could actually keep.
///
/// The worker decodes into a local vector and merges it into the pane's
/// charged store only at the end of the batch, so that vector is **uncharged**
/// while it fills. Trimming it against the fixed per-pane constant let a pane
/// stage far more than it would be allowed to retain: at twenty panes the fair
/// share is ~12 MiB while staging still admitted 64 MiB, so panes decoding
/// concurrently could hold roughly 1.2 GiB that no ceiling ever saw — the
/// multi-gigabyte shape this work exists to remove, reintroduced behind the
/// merge.
///
/// Trimming to the budget the merge will apply means the staging vector never
/// holds bytes the pane is about to discard, so the transient peak stays
/// inside the same bound as the steady state. The budget comes from the pool
/// that the pane's `charge` counts against.
pub(super) fn trim_staged_inline_images(
    images: &mut Vec<InlineImage>,
    charge: &SharedInlineMediaCharge,
) {
    let budget = charge.lock().pool.pane_budget();
    trim_inline_images_to(images, budget);
}

/// Drop oldest images until the vector fits `byte_budget` and the count cap,
/// **returning** the evicted images rather than freeing them.
///
/// Each `InlineImage` holds an `Arc<[u8]>` over up to 4 MiB of pixels, and releasing the last
/// reference calls the allocator, which costs far more than moving the entries. The pane's image
/// store is locked while this runs and the render path takes the same lock, so handing the images
/// back lets the caller free them after releasing it.
///
/// Always retains the newest image even when it alone exceeds the budget: a
/// pane that renders nothing is a worse outcome than one that briefly holds a
/// single oversized image, and [`MAX_SINGLE_INLINE_IMAGE_BYTES`] already bounds
/// how large that one image can be.
#[must_use = "the evicted images must be dropped outside the lock, or the \
              allocator pause this exists to avoid happens anyway"]
fn take_trimmed_inline_images(images: &mut impl ImageList, byte_budget: usize) -> Vec<InlineImage> {
    TrimPlan::new(images.view(), byte_budget).take(images)
}

/// What the list retains before and after a trim, and the newest pixel buffer to evict.
struct TrimPlan {
    /// Distinct buffers and their bytes before the trim.
    before: ResourceAmount,
    /// Distinct buffers and their bytes the trim keeps.
    after: ResourceAmount,
    /// The id of the newest evicted buffer, or `None` when everything fits.
    cutoff: Option<u64>,
}

impl TrimPlan {
    /// Plan the trim of `images` to `byte_budget` and the count cap, oldest buffer first.
    fn new(images: &[InlineImage], byte_budget: usize) -> Self {
        if images.is_sorted_by_key(|image| image.id) {
            // When: images are in id order, all placements of each buffer are adjacent.
            return Self::from_buffers(|| ordered_pixel_buffers(images), byte_budget);
        }
        let buffers = sorted_pixel_buffers(images);
        Self::from_buffers(|| buffers.iter().copied(), byte_budget)
    }

    // Replay only the oldest prefix needed to fit the limits, always keeping the newest buffer.
    fn from_buffers<I: Iterator<Item = (u64, usize)>>(
        buffers: impl Fn() -> I,
        byte_budget: usize,
    ) -> Self {
        let before = pixel_amount(buffers());
        let mut after = before;
        let mut cutoff = None;
        for (id, bytes) in buffers() {
            if after.items <= MAX_RETAINED_INLINE_IMAGES
                && (after.bytes <= byte_budget || after.items == 1)
            {
                // When: after fits both limits or only the newest buffer remains, stop evicting.
                break;
            }
            after.bytes = after.bytes.saturating_sub(bytes);
            after.items -= 1;
            cutoff = Some(id);
        }
        Self { before, after, cutoff }
    }

    /// Carry the plan out on the list it was made from, returning the evicted entries. With
    /// nothing to evict the list is not edited.
    fn take(&self, images: &mut impl ImageList) -> Vec<InlineImage> {
        let Some(cutoff) = self.cutoff else {
            // When: cutoff is None, everything fits, so no entry moves and the list is not edited.
            return Vec::new();
        };
        // Removed in place, in entry order, keeping the order of the rest.
        images.edit().extract_if(.., |image| image.id <= cutoff).collect()
    }
}

fn trim_inline_images_to(images: &mut Vec<InlineImage>, byte_budget: usize) {
    drop(take_trimmed_inline_images(images, byte_budget));
}

/// Bytes and images this pane retains as decoded inline media.
///
/// This is the same figure [`trim_inline_images_to`] enforces against
/// [`MAX_RETAINED_INLINE_IMAGE_BYTES`], exposed so a governor charges what the
/// pane actually admits rather than a second estimate of it.
///
/// Counts the pixel allocation each [`InlineImage`] owns. `bgra` is an
/// `Arc<[u8]>` shared with the renderer, so this is the *allocation* size, not
/// a per-holder copy: an owner that also counted the renderer's clone of the
/// same image would charge one buffer twice.
///
/// A kitty image with several placements has several entries sharing one `id` and one buffer;
/// it is counted once, as one item.
#[must_use]
pub(super) fn retained_inline_media(images: &[InlineImage]) -> ResourceAmount {
    if images.is_sorted_by_key(|image| image.id) {
        // When: images are in id order, counting adjacent placements needs no scratch storage.
        return pixel_amount(ordered_pixel_buffers(images));
    }
    pixel_amount(sorted_pixel_buffers(images).into_iter())
}

fn pixel_amount(buffers: impl Iterator<Item = (u64, usize)>) -> ResourceAmount {
    buffers.fold(ResourceAmount::default(), |total, (_, bytes)| ResourceAmount {
        bytes: total.bytes.saturating_add(bytes),
        items: total.items + 1,
    })
}

// A nondecreasing list has one contiguous group per pixel buffer, oldest first by decode id.
fn ordered_pixel_buffers(images: &[InlineImage]) -> impl Iterator<Item = (u64, usize)> + '_ {
    images
        .chunk_by(|left, right| left.id == right.id)
        .map(|group| (group[0].id, group[0].bgra.len()))
}

// Re-placing an older kitty image can separate its entries. Sort only the metadata, not placements.
fn sorted_pixel_buffers(images: &[InlineImage]) -> smallvec::SmallVec<[(u64, usize); 16]> {
    // Size a single spill for all placements, since duplicates occupy space until deduplication.
    let mut buffers = smallvec::SmallVec::with_capacity(images.len());
    buffers.extend(images.iter().map(|image| (image.id, image.bgra.len())));
    buffers.sort_unstable_by_key(|(id, _)| *id);
    buffers.dedup_by_key(|(id, _)| *id);
    buffers
}

#[path = "media_sixel.rs"]
mod media_sixel;
use media_sixel::decode_sixel;
#[path = "media_flight.rs"]
mod media_flight;
#[path = "media_kitty.rs"]
mod media_kitty;
#[cfg(unix)]
#[path = "media_kitty_file.rs"]
mod media_kitty_file;
#[cfg(all(test, target_os = "linux"))]
pub(super) use media_kitty_file::filesystem_allowed;
#[cfg(all(test, unix))]
pub(super) use media_kitty_file::{file_location_allowed, open_canonical, read_with_roots};
#[path = "media_store.rs"]
mod media_store;
pub(super) use media_flight::{anchor_at, anchor_of, key_of, ImageAnchor, NOWHERE};
#[cfg(test)]
pub(super) use media_kitty::INFLATE_CALLS;
#[cfg(test)]
pub(super) use media_kitty::MAX_KITTY_PLACEMENTS;
pub(super) use media_kitty::{apply_kitty, erase_images, take_unplaced, KittyError, KittyOp};
pub(super) use media_store::{ImageList, InlineImagesGuard, MediaBatch};
pub use media_store::{InlineImageStore, MediaSnapshot};

#[cfg(test)]
#[path = "media_tests.rs"]
mod media_tests;
#[cfg(test)]
#[path = "media_trim_tests.rs"]
mod media_trim_tests;
