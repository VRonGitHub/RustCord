// Adapted from Serein (https://github.com/ViceVerse-cz/Serein) at commit 31ebb5f,
// file `crates/discord-voice/src/video_encode_macos.rs`.
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//
// RustCord changes: the pictures ScreenCaptureKit delivers are encoded where they are, without
// copying them; a camera's are converted into the encoder's own buffers, which are reused; NV12
// instead of BGRA or RGB; one profile; the keyframe interval comes from the caller; a picture
// over the transport's limit is reported as `OVERSIZED` (dropped) instead of a failed encoder.
//! H.264 encoding by a Mac's video hardware (VideoToolbox), for Go Live and cameras.
//!
//! Encoded pictures arrive with length-prefixed NAL units and their parameter sets beside them.
//! They are rewritten to the Annex B byte stream the rest of the crate uses, with the parameter
//! sets in front of every keyframe.
// FFI: VideoToolbox, Core Media and Core Video calls are unsafe; each block states what it
// relies on.
#![allow(unsafe_code)]

use super::{HardwareConfig as Config, OVERSIZED};
use crate::stats::Engine;
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime, CMTimeFlags,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMSampleAttachmentKey_NotSync,
    kCMTimeInvalid, kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferPool, CVPixelBufferUnlockBaseAddress,
    kCVImageBufferYCbCrMatrix_ITU_R_601_4, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
    kCVReturnSuccess,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering,
    kVTCompressionPropertyKey_AllowTemporalCompression, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_DataRateLimits, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_MaxKeyFrameInterval, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTProfileLevel_H264_Main_AutoLevel,
    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
};
use std::{
    ffi::c_void,
    ptr::{NonNull, null, null_mut},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub(crate) const ENGINE: Engine = Engine::VideoToolbox;

const UNAVAILABLE: &str = "macOS hardware video encoding is unavailable";
const FAILED: &str = "macOS hardware video encoding failed";
const TIMESCALE: i32 = 90_000;
/// An H.264 stream has one of each; more than a few would be a broken one.
const MAX_PARAMETER_SETS: usize = 8;
const MAX_PARAMETER_SET: usize = 4096;

type Encoded = Result<(Vec<u8>, bool), &'static str>;

/// Where VideoToolbox leaves the picture it encoded last.
struct Output {
    /// `None` until it is done, and for one the encoder skipped to keep to its rate.
    picture: Option<Encoded>,
    max_bytes: usize,
}

struct Session(CFRetained<VTCompressionSession>);

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: Ends the callbacks, which use the output beside it.
        unsafe { self.0.invalidate() };
    }
}

// The session first: once it is dropped, nothing writes into the output any more.
pub(crate) struct Encoder {
    session: Session,
    output: Arc<Mutex<Output>>,
    config: Config,
    /// A camera's picture, before it goes into the encoder's memory.
    nv12: Vec<u8>,
    frame: i64,
}

fn number(value: u32) -> Result<CFRetained<CFNumber>, &'static str> {
    i32::try_from(value)
        .map(CFNumber::new_i32)
        .map_err(|_| UNAVAILABLE)
}

impl Encoder {
    pub(crate) fn new(config: Config) -> Result<Self, &'static str> {
        autoreleasepool(|_| Self::open(config, true))
    }

    /// `hardware`: fail where the Mac has none (a virtual one), instead of using Apple's
    /// software encoder.
    fn open(config: Config, hardware: bool) -> Result<Self, &'static str> {
        let width = i32::try_from(config.width).map_err(|_| UNAVAILABLE)?;
        let height = i32::try_from(config.height).map_err(|_| UNAVAILABLE)?;
        let output = Arc::new(Mutex::new(Output {
            picture: None,
            max_bytes: config.max_bytes,
        }));
        // SAFETY: Static keys are valid strings; the values have the types their keys ask for.
        let (specification, attributes) = unsafe {
            let format = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32);
            // Empty: memory the video hardware can read, with no further wishes.
            let surface = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
            let (format, surface): (&CFType, &CFType) = (&format, surface.as_opaque());
            (
                CFDictionary::from_slices(
                    &[kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder],
                    &[CFBoolean::new(hardware)],
                ),
                CFDictionary::from_slices(
                    &[
                        kCVPixelBufferPixelFormatTypeKey,
                        kCVPixelBufferIOSurfacePropertiesKey,
                    ],
                    &[format, surface],
                ),
            )
        };
        let mut session: *mut VTCompressionSession = null_mut();
        // SAFETY: The callback's pointer is the output, which outlives the session (see the order
        // of `Encoder`'s fields); the callback only uses that.
        let status = unsafe {
            VTCompressionSession::create(
                None,
                width,
                height,
                kCMVideoCodecType_H264,
                Some(specification.as_opaque()),
                Some(attributes.as_opaque()),
                None,
                Some(encoded),
                Arc::as_ptr(&output).cast_mut().cast::<c_void>(),
                NonNull::from(&mut session),
            )
        };
        let session = NonNull::new(session)
            .filter(|_| status == 0)
            // SAFETY: Create hands over a reference when it succeeds.
            .map(|session| Session(unsafe { CFRetained::from_raw(session) }))
            .ok_or(UNAVAILABLE)?;
        let encoder = Self {
            session,
            output,
            config,
            nv12: Vec::new(),
            frame: 0,
        };
        encoder.configure()?;
        // SAFETY: The session is valid and configured.
        if unsafe { encoder.session.0.prepare_to_encode_frames() } != 0 {
            return Err(UNAVAILABLE);
        }
        Ok(encoder)
    }

    fn configure(&self) -> Result<(), &'static str> {
        let fps = number(self.config.fps)?;
        let interval = number(self.config.keyframe_interval.max(1))?;
        // SAFETY: Static keys and values are valid strings; each value has its key's type.
        unsafe {
            self.set(kVTCompressionPropertyKey_RealTime, CFBoolean::new(true))?;
            self.set(
                kVTCompressionPropertyKey_AllowFrameReordering,
                CFBoolean::new(false),
            )?;
            self.set(
                kVTCompressionPropertyKey_AllowTemporalCompression,
                CFBoolean::new(true),
            )?;
            self.set(
                kVTCompressionPropertyKey_ProfileLevel,
                kVTProfileLevel_H264_Main_AutoLevel,
            )?;
            self.set(kVTCompressionPropertyKey_ExpectedFrameRate, &fps)?;
            self.set(kVTCompressionPropertyKey_MaxKeyFrameInterval, &interval)?;
            // Only tells viewers what the colours are, which they assume anyway.
            let _ = self.set(
                kVTCompressionPropertyKey_YCbCrMatrix,
                kCVImageBufferYCbCrMatrix_ITU_R_601_4,
            );
        }
        self.rate(self.config.bit_rate)
    }

    fn rate(&self, bit_rate: u32) -> Result<(), &'static str> {
        // At most half as much again in any one second, so that a keyframe of a busy screen
        // stays well under the transport's limit.
        let (bytes, second) = (number(bit_rate / 8 * 3 / 2)?, CFNumber::new_f64(1.0));
        let limits = CFArray::from_objects(&[&*bytes, &*second]);
        let average = number(bit_rate)?;
        // SAFETY: Static keys; each value has its key's type.
        unsafe {
            self.set(kVTCompressionPropertyKey_AverageBitRate, &average)?;
            // Not every encoder knows this one.
            let _ = self.set(kVTCompressionPropertyKey_DataRateLimits, limits.as_opaque());
        }
        Ok(())
    }

    pub(crate) fn set_bitrate(&mut self, bitrate: u32) -> Result<(), &'static str> {
        autoreleasepool(|_| self.rate(bitrate))
    }

    /// # Safety
    /// `value` must have the type VideoToolbox documents for `key`.
    unsafe fn set(&self, key: &CFString, value: &CFType) -> Result<(), &'static str> {
        // SAFETY: A compression session is a session; the caller vouches for the value.
        let status = unsafe { VTSessionSetProperty(&self.session.0, key, Some(value)) };
        (status == 0).then_some(()).ok_or(UNAVAILABLE)
    }

    /// Encode one `length`-byte NV12 picture that `fill` writes.
    pub(crate) fn encode_with(
        &mut self,
        length: usize,
        force_keyframe: bool,
        fill: impl FnOnce(&mut [u8]) -> Result<(), &'static str>,
    ) -> Encoded {
        if length != self.config.width as usize * self.config.height as usize * 3 / 2 {
            return Err(FAILED);
        }
        self.nv12.resize(length, 0);
        fill(&mut self.nv12)?;
        let picture = self.picture()?;
        self.encode(&picture, force_keyframe)
    }

    /// The picture in `nv12`, in a buffer of the encoder's.
    fn picture(&self) -> Result<CFRetained<CVPixelBuffer>, &'static str> {
        let (width, height) = (self.config.width as usize, self.config.height as usize);
        let mut buffer: *mut CVPixelBuffer = null_mut();
        // SAFETY: The session's own pool; the pointer is to a local, and Create hands over a
        // reference when it succeeds.
        let buffer = unsafe {
            let pool = self.session.0.pixel_buffer_pool().ok_or(FAILED)?;
            let status =
                CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut buffer));
            NonNull::new(buffer)
                .filter(|_| status == kCVReturnSuccess)
                .map(|buffer| CFRetained::from_raw(buffer))
                .ok_or(FAILED)?
        };
        if !is_picture(&buffer, width, height) {
            return Err(FAILED);
        }
        // SAFETY: Locked and unlocked with the same flags. While locked, each plane is as many
        // rows as it says of `stride` bytes at its base address, and only this writes to them.
        unsafe {
            if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags(0)) != kCVReturnSuccess {
                return Err(FAILED);
            }
            let (y, uv) = self.nv12.split_at(width * height);
            let mut copied = Ok(());
            for (index, (plane, rows)) in [(y, height), (uv, height / 2)].into_iter().enumerate() {
                let base = CVPixelBufferGetBaseAddressOfPlane(&buffer, index).cast::<u8>();
                let stride = CVPixelBufferGetBytesPerRowOfPlane(&buffer, index);
                if base.is_null()
                    || stride < width
                    || CVPixelBufferGetHeightOfPlane(&buffer, index) < rows
                {
                    copied = Err(FAILED);
                    break;
                }
                let target = std::slice::from_raw_parts_mut(base, stride * rows);
                for (row, target) in plane
                    .chunks_exact(width)
                    .zip(target.chunks_exact_mut(stride))
                {
                    target[..width].copy_from_slice(row);
                }
            }
            CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0));
            copied?;
        }
        Ok(buffer)
    }

    /// Encodes one NV12 picture, which VideoToolbox scales if it isn't of the configured size.
    /// Empty when the encoder skipped it to keep to its rate.
    pub(crate) fn encode(&mut self, picture: &CVPixelBuffer, force_keyframe: bool) -> Encoded {
        let (width, height) = (CVPixelBufferGetWidth(picture), CVPixelBufferGetHeight(picture));
        if !is_picture(picture, width, height) {
            return Err(FAILED);
        }
        autoreleasepool(|_| {
            let duration = i64::from(TIMESCALE) / i64::from(self.config.fps.max(1));
            let time = |value: i64| CMTime {
                value,
                timescale: TIMESCALE,
                flags: CMTimeFlags::Valid,
                epoch: 0,
            };
            let at = time(self.frame * duration);
            self.frame += 1;
            // SAFETY: The static key is a valid string, and its value a boolean.
            let force = force_keyframe.then(|| unsafe {
                CFDictionary::from_slices(
                    &[kVTEncodeFrameOptionKey_ForceKeyFrame],
                    &[CFBoolean::new(true)],
                )
            });
            self.output().picture = None;
            // SAFETY: Picture and options live through the calls. The second one returns only
            // once the callback has had the picture, so nothing is encoded in the background.
            let status = unsafe {
                match self.session.0.encode_frame(
                    picture,
                    at,
                    time(duration),
                    force.as_deref().map(CFDictionary::as_opaque),
                    null_mut(),
                    null_mut(),
                ) {
                    0 => self.session.0.complete_frames(kCMTimeInvalid),
                    failed => failed,
                }
            };
            if status != 0 {
                return Err(FAILED);
            }
            self.output().picture.take().unwrap_or(Ok((Vec::new(), false)))
        })
    }

    fn output(&self) -> MutexGuard<'_, Output> {
        self.output.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether this is an NV12 picture of the size.
fn is_picture(picture: &CVPixelBuffer, width: usize, height: usize) -> bool {
    CVPixelBufferGetPixelFormatType(picture) == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        && CVPixelBufferGetPlaneCount(picture) == 2
        && (CVPixelBufferGetWidth(picture), CVPixelBufferGetHeight(picture)) == (width, height)
}

unsafe extern "C-unwind" fn encoded(
    output: *mut c_void,
    _picture: *mut c_void,
    status: i32,
    flags: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    // SAFETY: The encoder's output, there as long as the session (see `Encoder`'s fields).
    let output = unsafe { &*output.cast::<Mutex<Output>>() };
    let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
    if status != 0 {
        output.picture = Some(Err(FAILED));
    // SAFETY: Null, or a sample that lives during the call.
    } else if let Some(sample) = unsafe { sample.as_ref() }
        && !flags.contains(VTEncodeInfoFlags::FrameDropped)
    {
        // SAFETY: A valid sample.
        output.picture = Some(unsafe { annex_b(sample, output.max_bytes) });
    }
}

/// One encoded sample as an Annex B access unit, parameter sets first if it is a keyframe.
///
/// # Safety
/// `sample` must be one that VideoToolbox encoded.
unsafe fn annex_b(sample: &CMSampleBuffer, max_bytes: usize) -> Encoded {
    // SAFETY: Reads a valid sample; the block is copied into a buffer of its length.
    let (sets, header, avcc) = unsafe {
        let format = sample.format_description().ok_or(FAILED)?;
        let (sets, header) = parameter_sets(&format)?;
        let block = sample.data_buffer().ok_or(FAILED)?;
        let length = block.data_length();
        if length == 0 {
            return Err(FAILED);
        }
        if length > max_bytes {
            return Err(OVERSIZED);
        }
        let mut avcc = vec![0u8; length];
        let target = NonNull::from(avcc.as_mut_slice()).cast::<c_void>();
        if block.copy_data_bytes(0, length, target) != 0 {
            return Err(FAILED);
        }
        (sets, header, avcc)
    };
    const START: [u8; 4] = [0, 0, 0, 1];
    // SAFETY: The caller's sample.
    let sets = if unsafe { is_sync(sample) } { sets } else { Vec::new() };
    let extra: usize = sets.iter().map(|set| START.len() + set.len()).sum();
    // (A header is as long as a start code; the few bytes more are for shorter ones.)
    let mut frame = Vec::with_capacity(extra + avcc.len() + 64);
    for set in &sets {
        frame.extend_from_slice(&START);
        frame.extend_from_slice(set);
    }
    let mut rest = avcc.as_slice();
    while !rest.is_empty() {
        let (length, data) = rest.split_at_checked(header).ok_or(FAILED)?;
        let length = length
            .iter()
            .fold(0usize, |length, byte| length << 8 | usize::from(*byte));
        let (nal, next) = data.split_at_checked(length).ok_or(FAILED)?;
        if nal.is_empty() {
            return Err(FAILED);
        }
        frame.extend_from_slice(&START);
        frame.extend_from_slice(nal);
        rest = next;
    }
    if frame.len() > max_bytes {
        return Err(OVERSIZED);
    }
    crate::video::validate_source(&frame).map_err(|_| FAILED)?;
    let keyframe = !sets.is_empty() && crate::video_codec::is_keyframe(&frame);
    Ok((frame, keyframe))
}

/// Whether a decoder can start with this sample.
///
/// # Safety
/// `sample` must be one that VideoToolbox encoded.
unsafe fn is_sync(sample: &CMSampleBuffer) -> bool {
    // SAFETY: The array has one dictionary for each sample, and this key a boolean.
    unsafe {
        let Some(attachments) = sample.sample_attachments_array(false) else {
            return true;
        };
        if attachments.count() == 0 {
            return true;
        }
        let info = attachments.value_at_index(0).cast::<CFDictionary>();
        info.as_ref()
            .and_then(|info| {
                let key = std::ptr::from_ref(kCMSampleAttachmentKey_NotSync);
                info.value(key.cast()).cast::<CFBoolean>().as_ref()
            })
            .is_none_or(|not_sync| !not_sync.as_bool())
    }
}

/// The stream's parameter sets, and how many bytes long the lengths before its NAL units are.
fn parameter_sets(format: &CMFormatDescription) -> Result<(Vec<Vec<u8>>, usize), &'static str> {
    let mut sets = Vec::new();
    let (mut count, mut header) = (1, 0);
    while sets.len() < count {
        let (mut set, mut length): (*const u8, usize) = (null(), 0);
        // SAFETY: Pointers to locals; what comes back belongs to the description and is copied
        // while that is there.
        let status = unsafe {
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                format,
                sets.len(),
                &mut set,
                &mut length,
                &mut count,
                &mut header,
            )
        };
        if status != 0
            || set.is_null()
            || !(1..=MAX_PARAMETER_SET).contains(&length)
            || count > MAX_PARAMETER_SETS
        {
            return Err(FAILED);
        }
        // SAFETY: As above.
        sets.push(unsafe { std::slice::from_raw_parts(set, length) }.to_vec());
    }
    match usize::try_from(header) {
        Ok(header @ 1..=4) => Ok((sets, header)),
        _ => Err(FAILED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: Config = Config {
        width: 640,
        height: 360,
        fps: 30,
        bit_rate: 2_000_000,
        max_bytes: 2 * 1024 * 1024,
        keyframe_interval: 150,
    };

    /// Four plain colours, a quarter of the picture each, as (Y, U, V).
    const COLOURS: [(u8, u8, u8); 4] = [(82, 90, 240), (145, 54, 34), (41, 240, 110), (200, 128, 128)];

    fn quarters(picture: &mut [u8], (width, height): (usize, usize)) {
        let quarter = |x: usize, y: usize| COLOURS[usize::from(x >= width / 2) + 2 * usize::from(y >= height / 2)];
        let (luma, chroma) = picture.split_at_mut(width * height);
        for (index, y) in luma.iter_mut().enumerate() {
            *y = quarter(index % width, index / width).0;
        }
        for (index, uv) in chroma.chunks_exact_mut(2).enumerate() {
            let (_, u, v) = quarter(index * 2 % width, index * 2 / width * 2);
            uv.copy_from_slice(&[u, v]);
        }
    }

    /// The Mac's own encoder, or Apple's software one on a virtual Mac.
    fn encoder(config: Config) -> Encoder {
        Encoder::open(config, true)
            .or_else(|_| Encoder::open(config, false))
            .expect("a video encoder")
    }

    #[test]
    fn a_viewer_sees_the_same_picture() {
        let mut encoder = encoder(CONFIG);
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        let (mut keyframes, mut others) = (0, 0);
        for index in 0..8 {
            let force = index == 4;
            let (data, keyframe) = encoder
                .encode_with(640 * 360 * 3 / 2, force, |picture| {
                    quarters(picture, (640, 360));
                    Ok(())
                })
                .unwrap();
            assert!(!data.is_empty(), "picture {index} skipped");
            crate::video::validate_source(&data).unwrap();
            assert_eq!(keyframe, index == 0 || force, "picture {index}");
            assert_eq!(keyframe, crate::video_codec::is_keyframe(&data));
            // A viewer who has just come can start with any keyframe.
            assert_eq!(keyframe, crate::video_codec::has_parameter_sets(&data));
            if keyframe { keyframes += 1 } else { others += 1 }
            shows_the_quarters(&mut decoder, &data);
        }
        assert_eq!((keyframes, others), (2, 6));
        encoder.set_bitrate(700_000).unwrap();
        assert!(encoder.encode_with(100, false, |_| Ok(())).is_err());
    }

    /// Of 640x360, in their colours.
    fn shows_the_quarters(decoder: &mut openh264::decoder::Decoder, data: &[u8]) {
        use openh264::formats::YUVSource;
        let sent = crate::video_sps::normalize(data).unwrap();
        let seen = crate::video_sps::in_order(&sent);
        let picture = decoder.decode(&seen).unwrap().expect("a picture");
        assert_eq!(picture.dimensions(), (640, 360));
        let (stride, chroma, _) = picture.strides();
        for (at, colour) in [(160, 90), (480, 90), (160, 270), (480, 270)].into_iter().zip(COLOURS) {
            let (x, y) = at;
            let seen = (
                picture.y()[y * stride + x],
                picture.u()[y / 2 * chroma + x / 2],
                picture.v()[y / 2 * chroma + x / 2],
            );
            let near = |a: u8, b: u8| a.abs_diff(b) <= 6;
            assert!(
                near(seen.0, colour.0) && near(seen.1, colour.1) && near(seen.2, colour.2),
                "{seen:?} instead of {colour:?}"
            );
        }
    }

    /// What a share does over a poor connection: the screen still comes in its own size.
    #[test]
    fn a_larger_picture_is_scaled_to_the_size_that_is_sent() {
        let mut screen = encoder(Config { width: 1280, height: 720, ..CONFIG });
        screen.nv12 = vec![0; 1280 * 720 * 3 / 2];
        quarters(&mut screen.nv12, (1280, 720));
        let picture = screen.picture().unwrap();
        let mut encoder = encoder(CONFIG);
        let (data, keyframe) = encoder.encode(&picture, true).unwrap();
        assert!(keyframe);
        shows_the_quarters(&mut openh264::decoder::Decoder::new().unwrap(), &data);
    }

    #[test]
    fn a_picture_over_the_limit_is_told_apart() {
        let mut encoder = encoder(Config { max_bytes: 200, ..CONFIG });
        let noise = |picture: &mut [u8]| {
            let mut seed = 1u32;
            for byte in picture {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                *byte = (seed >> 16) as u8;
            }
            Ok(())
        };
        assert_eq!(encoder.encode_with(640 * 360 * 3 / 2, true, noise), Err(OVERSIZED));
    }
}
