//! A whole screen through DXGI Desktop Duplication, for Windows 10, and for Windows 11 where
//! Windows Graphics Capture has stopped answering.
//!
//! On Windows 10, Windows Graphics Capture draws a yellow border around a shared screen, and
//! nothing turns it off: `IsBorderRequired` arrived with Windows 11 (issue #208). Desktop
//! Duplication, which OBS's display capture also uses, draws no border. Where Windows refuses
//! it, Windows Graphics Capture shares the screen as before. Windows 11 keeps Windows Graphics
//! Capture, which hides its border there, for as long as it answers.
#![allow(unsafe_code)]

use super::Flags;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{RecvTimeoutError, sync_channel},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{E_ACCESSDENIED, E_INVALIDARG, HMODULE},
    Graphics::{
        Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
        Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
            D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
            D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        },
        Dxgi::{
            Common::{
                DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE90,
                DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC,
            },
            CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_NOT_CURRENTLY_AVAILABLE,
            DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIFactory1, IDXGIOutput1,
            IDXGIOutputDuplication, IDXGIResource,
        },
        Gdi::HMONITOR,
    },
};
use windows::core::Interface;

/// How long one wait for a new picture lasts, so that a stop is noticed soon.
const WAIT_MS: u32 = 100;
/// How long opening a screen may take; it takes well under a second.
const OPEN_WAIT: Duration = Duration::from_secs(4);
/// The pause before opening the screen again after Windows took it away.
const REOPEN_DELAY: Duration = Duration::from_millis(250);
/// How long a screen that was being shared may be refused before it counts as gone: while a
/// game changes the display mode, it can be missing altogether.
const GONE_AFTER: Duration = Duration::from_secs(3);

/// Why the screen can't be duplicated (now).
pub(super) enum Error {
    /// Not at the moment: the display mode is changing, or the secure desktop (a UAC prompt,
    /// Ctrl+Alt+Del) is up.
    Lost,
    /// RustCord itself is still duplicating the screen, or too many programs are.
    Held,
    /// For good: the screen is gone, or Windows refuses.
    Failed(&'static str),
}

/// A screen being duplicated on a thread of its own; dropping it ends the thread.
pub(super) struct Duplication {
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Duplication {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Duplicate `monitor` into `flags`' frames, or say why that can't be done.
pub(super) fn start(monitor: HMONITOR, mut flags: Flags) -> Result<Duplication, Error> {
    let quit = Arc::new(AtomicBool::new(false));
    let (opened, outcome) = sync_channel(1);
    // (As a number: the handle only names the screen, and the thread must be sendable.)
    let screen_id = monitor.0 as usize;
    let thread_quit = quit.clone();
    // The screen is opened on the thread that uses it (Direct3D objects stay on one thread).
    let thread = std::thread::Builder::new()
        .name("rustcord-screen-duplication".into())
        .spawn(move || {
            let monitor = HMONITOR(screen_id as *mut _);
            match Screen::open(monitor) {
                Ok(screen) => {
                    let _ = opened.send(Ok(()));
                    run(screen, monitor, &mut flags, &thread_quit);
                }
                Err(error) => {
                    let _ = opened.send(Err(error));
                }
            }
        })
        .map_err(|_| Error::Failed("no thread could be started"))?;
    match outcome.recv_timeout(OPEN_WAIT) {
        Ok(opened) => opened?,
        Err(RecvTimeoutError::Disconnected) => return Err(Error::Failed("the duplication thread ended")),
        Err(RecvTimeoutError::Timeout) => {
            // The thread is left behind in Windows' call, and ends once that returns.
            quit.store(true, Ordering::Release);
            return Err(Error::Failed("Windows isn't responding"));
        }
    }
    Ok(Duplication {
        quit,
        thread: Some(thread),
    })
}

impl Error {
    pub(super) fn reason(&self) -> &'static str {
        match self {
            Error::Lost => "the screen is not available right now",
            Error::Held => "the screen is still being captured",
            Error::Failed(reason) => reason,
        }
    }
}

/// Hands on pictures until stopped, opening the screen again whenever Windows takes it away.
/// A screen that is gone for good ends the share, as Windows Graphics Capture does.
fn run(mut screen: Screen, monitor: HMONITOR, flags: &mut Flags, quit: &AtomicBool) {
    let gone = |flags: &Flags, error: &Error| {
        log::warn!("Go Live: the screen can't be shared any more ({})", error.reason());
        flags.stop.store(true, Ordering::Release);
    };
    while let Err(error) = screen.hand_on_all(flags, quit) {
        if matches!(error, Error::Failed(_)) {
            return gone(flags, &error);
        }
        // Windows lets a program duplicate a screen once at a time: this one has to go before
        // the screen can be opened again.
        drop(screen);
        let lost = Instant::now();
        screen = loop {
            std::thread::sleep(REOPEN_DELAY);
            if over(flags, quit) {
                return;
            }
            match Screen::open(monitor) {
                Ok(screen) => break screen,
                Err(Error::Lost) => {}
                Err(_) if lost.elapsed() < GONE_AFTER => {}
                Err(error) => return gone(flags, &error),
            }
        };
    }
}

fn over(flags: &Flags, quit: &AtomicBool) -> bool {
    quit.load(Ordering::Acquire) || flags.stop.load(Ordering::Acquire)
}

/// One screen's duplication and the Direct3D device it copies pictures with.
struct Screen {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    /// A copy of the picture the processor can read, remade when the size changes.
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    turn: Turn,
    /// A turned screen's picture, upright.
    upright: Vec<u8>,
}

/// How far the screen is turned, clockwise. Its pictures come as if it weren't.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    Not,
    Quarter,
    Half,
    ThreeQuarters,
}

impl From<DXGI_MODE_ROTATION> for Turn {
    fn from(rotation: DXGI_MODE_ROTATION) -> Self {
        match rotation {
            DXGI_MODE_ROTATION_ROTATE90 => Turn::Quarter,
            DXGI_MODE_ROTATION_ROTATE180 => Turn::Half,
            DXGI_MODE_ROTATION_ROTATE270 => Turn::ThreeQuarters,
            _ => Turn::Not,
        }
    }
}

impl Turn {
    /// Turns a picture of BGRA rows that lie `stride` bytes apart, into rows without gaps. The
    /// size it has then.
    fn apply(self, picture: &[u8], stride: usize, (width, height): (usize, usize), out: &mut Vec<u8>) -> (usize, usize) {
        /// Small enough that the rows a block reads and writes stay in the processor's cache.
        const BLOCK: usize = 32;
        let (wide, high) = match self {
            Turn::Not | Turn::Half => (width, height),
            Turn::Quarter | Turn::ThreeQuarters => (height, width),
        };
        out.resize(wide * high * 4, 0);
        let pixels = out.as_chunks_mut::<4>().0;
        for top in (0..high).step_by(BLOCK) {
            for left in (0..wide).step_by(BLOCK) {
                for y in top..(top + BLOCK).min(high) {
                    let row = &mut pixels[y * wide..][..wide];
                    for (x, pixel) in row.iter_mut().enumerate().take(left + BLOCK).skip(left) {
                        let (from_x, from_y) = match self {
                            Turn::Not => (x, y),
                            Turn::Quarter => (y, height - 1 - x),
                            Turn::Half => (width - 1 - x, height - 1 - y),
                            Turn::ThreeQuarters => (width - 1 - y, x),
                        };
                        pixel.copy_from_slice(&picture[from_y * stride + from_x * 4..][..4]);
                    }
                }
            }
        }
        (wide, high)
    }
}

/// A picture the screen has handed out. Dropping it gives it back.
struct Taken<'a> {
    screen: &'a mut Screen,
    picture: Option<IDXGIResource>,
    given_back: bool,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        let _ = self.give_back();
    }
}

impl Taken<'_> {
    fn give_back(&mut self) -> Result<(), Error> {
        self.picture = None;
        if std::mem::replace(&mut self.given_back, true) {
            return Ok(());
        }
        // SAFETY: acquired by `Screen::take`, and given back once.
        unsafe { self.screen.duplication.ReleaseFrame() }.map_err(|_| Error::Lost)
    }

    fn hand_on(mut self, flags: &mut Flags) -> Result<(), Error> {
        let copied = self.screen.copy(self.picture.take());
        // It goes back as soon as it is copied.
        let given_back = self.give_back();
        let (staging, width, height) = copied?;
        given_back?;
        self.screen.read(&staging, width, height, flags)
    }
}

impl Screen {
    /// Hands on pictures until the share is over.
    fn hand_on_all(&mut self, flags: &mut Flags, quit: &AtomicBool) -> Result<(), Error> {
        while !over(flags, quit) {
            // Nothing is taken before it is due: if it were left out, and nothing changed after
            // it, viewers would never see it. Windows adds to it what changes meanwhile.
            let wait = flags.due_in();
            if !wait.is_zero() {
                std::thread::sleep(wait.min(Duration::from_millis(u64::from(WAIT_MS))));
                continue;
            }
            let Some(taken) = self.take()? else { continue };
            if !flags.due() {
                continue;
            }
            // (A picture that didn't go out frees the encoder's slot for the next one.)
            taken.hand_on(flags).inspect_err(|_| flags.pending.store(false, Ordering::Release))?;
            if flags.once {
                break;
            }
        }
        Ok(())
    }

    fn open(monitor: HMONITOR) -> Result<Self, Error> {
        // SAFETY: DXGI and Direct3D 11 calls on interfaces this function holds; every out
        // pointer is a local of the type the call writes.
        unsafe {
            let factory: IDXGIFactory1 =
                CreateDXGIFactory1().map_err(|_| Error::Failed("DXGI is unavailable"))?;
            let mut adapter_index = 0;
            // Each graphics adapter's screens; the end of the list means the screen is gone.
            while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
                adapter_index += 1;
                let mut output_index = 0;
                while let Ok(output) = adapter.EnumOutputs(output_index) {
                    output_index += 1;
                    let Ok(desc) = output.GetDesc() else { continue };
                    if desc.Monitor != monitor {
                        continue;
                    }
                    // On the adapter that drives the screen: Windows refuses any other.
                    let mut device = None;
                    let mut context = None;
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                    .map_err(|_| Error::Failed("no Direct3D 11 device"))?;
                    let (Some(device), Some(context)) = (device, context) else {
                        return Err(Error::Failed("no Direct3D 11 device"));
                    };
                    let output: IDXGIOutput1 = output
                        .cast()
                        .map_err(|_| Error::Failed("Desktop Duplication is unavailable"))?;
                    let duplication = output.DuplicateOutput(&device).map_err(|error| match error.code() {
                        E_ACCESSDENIED | DXGI_ERROR_ACCESS_LOST => Error::Lost,
                        E_INVALIDARG | DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => Error::Held,
                        code => {
                            log::info!("Go Live: Windows refused to duplicate the screen ({code:?})");
                            Error::Failed("Windows refused to duplicate the screen")
                        }
                    })?;
                    return Ok(Self {
                        device,
                        context,
                        duplication,
                        staging: None,
                        turn: desc.Rotation.into(),
                        upright: Vec::new(),
                    });
                }
            }
            Err(Error::Failed("the screen is gone"))
        }
    }

    /// Waits a moment for a new picture.
    fn take(&mut self) -> Result<Option<Taken<'_>>, Error> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut picture: Option<IDXGIResource> = None;
        // SAFETY: both out pointers are locals of the types the call writes.
        match unsafe {
            self.duplication
                .AcquireNextFrame(WAIT_MS, &mut info, &mut picture)
        } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => return Err(Error::Lost),
            Err(_) => return Err(Error::Failed("Windows stopped duplicating the screen")),
        }
        let mut taken = Taken { screen: self, picture, given_back: false };
        // Nothing was drawn: the pointer moved, or it is what comes first, before the screen's
        // own first picture, which is black and on some PCs in a format of its own.
        if info.LastPresentTime == 0 {
            taken.give_back()?;
            return Ok(None);
        }
        Ok(Some(taken))
    }

    /// Hands on the staging texture.
    fn read(&mut self, staging: &ID3D11Texture2D, width: u32, height: u32, flags: &mut Flags) -> Result<(), Error> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the staging texture is the processor-readable one made for this device.
        unsafe {
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|_| Error::Lost)?;
        let stride = mapped.RowPitch as usize;
        // SAFETY: a mapped texture's memory holds `RowPitch` bytes for each of its rows, and
        // stays mapped until the Unmap below.
        let picture = unsafe {
            std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * height as usize)
        };
        let delivered = if self.turn == Turn::Not {
            flags.deliver(picture, stride, width, height)
        } else {
            let size = (width as usize, height as usize);
            let (wide, high) = self.turn.apply(picture, stride, size, &mut self.upright);
            flags.deliver(&self.upright, wide * 4, wide as u32, high as u32)
        };
        // SAFETY: mapped above.
        unsafe { self.context.Unmap(staging, 0) };
        delivered.map_err(Error::Failed)
    }

    /// Copies the picture into the staging texture; its size comes with it.
    fn copy(&mut self, resource: Option<IDXGIResource>) -> Result<(ID3D11Texture2D, u32, u32), Error> {
        let picture: ID3D11Texture2D = resource
            .and_then(|resource| resource.cast().ok())
            .ok_or(Error::Lost)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `desc` is the description type the call fills in.
        unsafe { picture.GetDesc(&mut desc) };
        // Desktop Duplication always hands out 8-bit BGRA, whatever the display mode.
        if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return Err(Error::Failed("the screen's picture format is not BGRA"));
        }
        let (width, height) = (desc.Width, desc.Height);
        let staging = match &self.staging {
            Some((texture, w, h)) if (*w, *h) == (width, height) => texture.clone(),
            _ => {
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut texture = None;
                // SAFETY: a valid description and a local for the new texture.
                unsafe {
                    self.device
                        .CreateTexture2D(&staging_desc, None, Some(&mut texture))
                }
                .map_err(|_| Error::Failed("no memory for the screen's picture"))?;
                let texture = texture.ok_or(Error::Failed("no memory for the screen's picture"))?;
                self.staging = Some((texture.clone(), width, height));
                texture
            }
        };
        // SAFETY: two textures of the same size and format on this device.
        unsafe { self.context.CopyResource(&staging, &picture) };
        Ok((staging, width, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbered pixels, `padding` bytes between the rows.
    fn picture(width: usize, height: usize, padding: usize) -> (Vec<u8>, usize) {
        let stride = width * 4 + padding;
        let mut bytes = vec![0xee; stride * height];
        for (y, row) in bytes.chunks_exact_mut(stride).enumerate() {
            for (x, pixel) in row[..width * 4].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = ((y * width + x) as u32).to_le_bytes();
            }
        }
        (bytes, stride)
    }

    fn numbers(bytes: &[u8]) -> Vec<u32> {
        bytes.as_chunks::<4>().0.iter().map(|pixel| u32::from_le_bytes(*pixel)).collect()
    }

    #[test]
    fn a_turned_screen_is_shared_upright() {
        // 0 1 2
        // 3 4 5
        let (small, stride) = picture(3, 2, 4);
        let mut out = Vec::new();
        for (turn, size, expected) in [
            (Turn::Not, (3, 2), [0, 1, 2, 3, 4, 5]),
            (Turn::Quarter, (2, 3), [3, 0, 4, 1, 5, 2]),
            (Turn::Half, (3, 2), [5, 4, 3, 2, 1, 0]),
            (Turn::ThreeQuarters, (2, 3), [2, 5, 1, 4, 0, 3]),
        ] {
            assert_eq!(turn.apply(&small, stride, (3, 2), &mut out), size, "{turn:?}");
            assert_eq!(numbers(&out), expected, "{turn:?}");
        }
    }

    #[test]
    fn turning_back_gives_the_same_picture() {
        // (More than a block, and not a whole number of them.)
        let (large, stride) = picture(101, 67, 12);
        let (plain, _) = picture(101, 67, 0);
        let (mut turned, mut back) = (Vec::new(), Vec::new());
        for (there, again) in [(Turn::Quarter, Turn::ThreeQuarters), (Turn::ThreeQuarters, Turn::Quarter), (Turn::Half, Turn::Half)] {
            let size = there.apply(&large, stride, (101, 67), &mut turned);
            assert_eq!(again.apply(&turned, size.0 * 4, size, &mut back), (101, 67));
            assert_eq!(back, plain, "{there:?}");
        }
    }

    /// What happens when the screen is opened anew while it still is open, as before 0.4.65:
    /// `cargo test -p voice --lib -- --ignored a_screen_is_duplicated_once`.
    #[test]
    #[ignore = "looks at the main screen"]
    fn a_screen_is_duplicated_once_at_a_time() {
        let monitor = windows_capture::monitor::Monitor::primary().unwrap();
        let monitor = HMONITOR(monitor.as_raw_hmonitor());
        let first = Screen::open(monitor).map_err(|error| error.reason()).unwrap();
        let second = Screen::open(monitor).map(|_| ()).map_err(|error| error.reason());
        assert_eq!(second, Err(Error::Held.reason()));
        drop(first);
        assert!(Screen::open(monitor).is_ok());
    }

    #[test]
    fn windows_rotations_are_read() {
        assert_eq!(Turn::from(DXGI_MODE_ROTATION::default()), Turn::Not);
        assert_eq!(Turn::from(DXGI_MODE_ROTATION(1)), Turn::Not);
        assert_eq!(Turn::from(DXGI_MODE_ROTATION_ROTATE90), Turn::Quarter);
        assert_eq!(Turn::from(DXGI_MODE_ROTATION_ROTATE180), Turn::Half);
        assert_eq!(Turn::from(DXGI_MODE_ROTATION_ROTATE270), Turn::ThreeQuarters);
    }
}
