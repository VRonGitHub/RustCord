// RustCord addition (not from Serein); MIT OR Apache-2.0 like the rest of the crate.
//! The parts of Apple's ScreenCaptureKit that RustCord uses. They are declared here instead of
//! coming from a binding crate, because those link the framework: RustCord also starts on
//! macOS 11, which doesn't have it (macOS 12.3 does). The framework is loaded, and its classes
//! and constants are looked up, when something is shared.
// FFI: the declarations follow Apple's headers. Methods are safe where any argument Rust can
// pass is one Apple allows.
#![allow(unsafe_code)]

use block2::DynBlock;
use dispatch2::DispatchQueue;
use objc2::{
    extern_class, extern_conformance, extern_methods, extern_protocol,
    rc::{Allocated, Retained},
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_foundation::{CFString, CGRect};
use objc2_core_graphics::CGColor;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSString};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    sync::OnceLock,
};

/// `SCStreamOutputType`: what a sample is.
pub(super) const PICTURE: isize = 0;
pub(super) const SOUND: isize = 1;
/// `SCFrameStatus`: a sample with a picture in it (new, or the first after a pause). The other
/// samples only say that nothing changed, or that there is nothing to show.
pub(super) const FRAME_COMPLETE: i64 = 0;
pub(super) const FRAME_STARTED: i64 = 4;
/// `SCContentSharingPickerMode`: what macOS' chooser offers.
pub(super) const PICK_WINDOW: usize = 1 << 0;
pub(super) const PICK_DISPLAY: usize = 1 << 4;
/// `SCCaptureResolutionType`: every pixel of a Retina screen.
pub(super) const RESOLUTION_BEST: isize = 1;
/// `SCStreamErrorCode`.
pub(super) const ERROR_DECLINED: isize = -3801;
pub(super) const ERROR_NO_SOURCE: isize = -3815;
/// Someone ended it in the menu bar.
pub(super) const ERROR_USER_STOPPED: isize = -3817;
pub(super) const ERROR_SOUND: isize = -3818;

/// Whether this macOS has ScreenCaptureKit (12.3 and newer), loading it the first time. The
/// classes below may only be used once this said yes.
pub(super) fn available() -> bool {
    const PATH: &CStr = c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit";
    const RTLD_LAZY: c_int = 1;
    const RTLD_GLOBAL: c_int = 8;
    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    }
    static LOADED: OnceLock<bool> = OnceLock::new();
    *LOADED.get_or_init(|| {
        // ScreenCaptureKit expects the process to know the window server, which the first
        // question about displays sees to (the application's own window long has).
        objc2_core_graphics::CGMainDisplayID();
        // SAFETY: Loads one of macOS' own frameworks, which then stays loaded.
        !unsafe { dlopen(PATH.as_ptr(), RTLD_LAZY | RTLD_GLOBAL) }.is_null()
    })
}

/// A framework's `NSString` constant, looked up when RustCord runs: naming it directly would
/// keep RustCord from starting at all on a macOS that doesn't have it.
pub(super) fn constant(symbol: &CStr) -> Option<&'static NSString> {
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    /// Search every image the process has loaded.
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
    // SAFETY: These constants are `NSString *const` variables, so dlsym returns the variable's
    // address (or null when this macOS lacks it); their strings live for the whole process.
    unsafe {
        let variable = dlsym(RTLD_DEFAULT, symbol.as_ptr()).cast::<*const NSString>();
        variable.as_ref().and_then(|string| string.as_ref())
    }
}

extern_class!(
    #[unsafe(super(NSObject))]
    pub(super) struct SCRunningApplication;
);

impl SCRunningApplication {
    extern_methods!(
        // Neither is there for every process, whatever Apple's header says.
        #[unsafe(method(applicationName))]
        pub(super) fn name(&self) -> Option<Retained<NSString>>;

        #[unsafe(method(bundleIdentifier))]
        pub(super) fn bundle(&self) -> Option<Retained<NSString>>;
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    pub(super) struct SCWindow;
);

impl SCWindow {
    extern_methods!(
        #[unsafe(method(windowID))]
        pub(super) fn id(&self) -> u32;

        /// In points, from the main screen's top left corner.
        #[unsafe(method(frame))]
        pub(super) fn frame(&self) -> CGRect;

        #[unsafe(method(title))]
        pub(super) fn title(&self) -> Option<Retained<NSString>>;

        #[unsafe(method(windowLayer))]
        pub(super) fn layer(&self) -> isize;

        #[unsafe(method(owningApplication))]
        pub(super) fn application(&self) -> Option<Retained<SCRunningApplication>>;

        #[unsafe(method(isOnScreen))]
        pub(super) fn is_on_screen(&self) -> bool;
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    pub(super) struct SCDisplay;
);

impl SCDisplay {
    extern_methods!(
        #[unsafe(method(displayID))]
        pub(super) fn id(&self) -> u32;

        /// In points, from the main screen's top left corner.
        #[unsafe(method(frame))]
        pub(super) fn frame(&self) -> CGRect;
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    pub(super) struct SCShareableContent;
);

impl SCShareableContent {
    extern_methods!(
        /// Hands `handler` what is there to share, or an error.
        #[unsafe(method(getShareableContentExcludingDesktopWindows:onScreenWindowsOnly:completionHandler:))]
        pub(super) fn get(
            without_desktop: bool,
            on_screen_only: bool,
            handler: &DynBlock<dyn Fn(*mut SCShareableContent, *mut NSError)>,
        );

        #[unsafe(method(windows))]
        pub(super) fn windows(&self) -> Retained<NSArray<SCWindow>>;

        #[unsafe(method(displays))]
        pub(super) fn displays(&self) -> Retained<NSArray<SCDisplay>>;
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    pub(super) struct SCContentFilter;
);

extern_conformance!(
    unsafe impl NSObjectProtocol for SCContentFilter {}
);

impl SCContentFilter {
    extern_methods!(
        /// One window, wherever it is and whatever covers it.
        #[unsafe(method(initWithDesktopIndependentWindow:))]
        pub(super) fn init_with_window(
            this: Allocated<Self>,
            window: &SCWindow,
        ) -> Retained<Self>;

        #[unsafe(method(initWithDisplay:excludingWindows:))]
        pub(super) fn init_with_display(
            this: Allocated<Self>,
            display: &SCDisplay,
            excluded: &NSArray<SCWindow>,
        ) -> Retained<Self>;

        /// Its place and size in points (macOS 14).
        #[unsafe(method(contentRect))]
        pub(super) fn content_rect(&self) -> CGRect;

        /// How many pixels make a point (macOS 14).
        #[unsafe(method(pointPixelScale))]
        pub(super) fn point_pixel_scale(&self) -> f32;

        /// (macOS 15.2)
        #[unsafe(method(includedWindows))]
        pub(super) fn windows(&self) -> Option<Retained<NSArray<SCWindow>>>;
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    pub(super) struct SCStreamConfiguration;
);

extern_conformance!(
    unsafe impl NSObjectProtocol for SCStreamConfiguration {}
);

impl SCStreamConfiguration {
    extern_methods!(
        #[unsafe(method(new))]
        pub(super) fn new() -> Retained<Self>;

        /// The delivered pictures' size, in pixels.
        #[unsafe(method(setWidth:))]
        pub(super) fn set_width(&self, width: usize);

        #[unsafe(method(setHeight:))]
        pub(super) fn set_height(&self, height: usize);

        #[unsafe(method(setMinimumFrameInterval:))]
        pub(super) fn set_minimum_frame_interval(&self, interval: CMTime);

        #[unsafe(method(setPixelFormat:))]
        pub(super) fn set_pixel_format(&self, format: u32);

        /// Enlarge what is smaller than the picture, too.
        #[unsafe(method(setScalesToFit:))]
        pub(super) fn set_scales_to_fit(&self, scales: bool);

        #[unsafe(method(setShowsCursor:))]
        pub(super) fn set_shows_cursor(&self, shows: bool);

        /// Not kept alive by the configuration: only constants fit.
        #[unsafe(method(setBackgroundColor:))]
        pub(super) unsafe fn set_background_color(&self, color: &CGColor);

        /// Where in the delivered picture the content goes, in pixels.
        #[unsafe(method(setDestinationRect:))]
        pub(super) fn set_destination_rect(&self, rect: CGRect);

        #[unsafe(method(setQueueDepth:))]
        pub(super) fn set_queue_depth(&self, pictures: isize);

        /// Not kept alive by the configuration: only constants fit.
        #[unsafe(method(setColorMatrix:))]
        pub(super) unsafe fn set_color_matrix(&self, matrix: &CFString);

        /// Not kept alive by the configuration: only constants fit.
        #[unsafe(method(setColorSpaceName:))]
        pub(super) unsafe fn set_color_space_name(&self, name: &CFString);

        /// (macOS 13, like the three below)
        #[unsafe(method(setCapturesAudio:))]
        pub(super) fn set_captures_audio(&self, captures: bool);

        #[unsafe(method(setSampleRate:))]
        pub(super) fn set_sample_rate(&self, rate: isize);

        #[unsafe(method(setChannelCount:))]
        pub(super) fn set_channel_count(&self, channels: isize);

        #[unsafe(method(setExcludesCurrentProcessAudio:))]
        pub(super) fn set_excludes_current_process_audio(&self, excludes: bool);

        /// (macOS 14, like the one below)
        #[unsafe(method(setIgnoreShadowsSingleWindow:))]
        pub(super) fn set_ignore_shadows_single_window(&self, ignore: bool);

        #[unsafe(method(setCaptureResolution:))]
        pub(super) fn set_capture_resolution(&self, resolution: isize);
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    pub(super) struct SCStream;
);

impl SCStream {
    extern_methods!(
        #[unsafe(method(initWithFilter:configuration:delegate:))]
        pub(super) fn init_with_filter(
            this: Allocated<Self>,
            filter: &SCContentFilter,
            configuration: &SCStreamConfiguration,
            delegate: Option<&ProtocolObject<dyn SCStreamDelegate>>,
        ) -> Retained<Self>;

        #[unsafe(method(addStreamOutput:type:sampleHandlerQueue:error:_))]
        pub(super) fn add_output(
            &self,
            output: &ProtocolObject<dyn SCStreamOutput>,
            kind: isize,
            queue: Option<&DispatchQueue>,
        ) -> Result<(), Retained<NSError>>;

        #[unsafe(method(updateConfiguration:completionHandler:))]
        pub(super) fn update_configuration(
            &self,
            configuration: &SCStreamConfiguration,
            handler: Option<&DynBlock<dyn Fn(*mut NSError)>>,
        );

        #[unsafe(method(startCaptureWithCompletionHandler:))]
        pub(super) fn start(&self, handler: Option<&DynBlock<dyn Fn(*mut NSError)>>);

        #[unsafe(method(stopCaptureWithCompletionHandler:))]
        pub(super) fn stop(&self, handler: Option<&DynBlock<dyn Fn(*mut NSError)>>);
    );
}

extern_protocol!(
    /// Receives a stream's samples, on the queue it was added with.
    pub(super) unsafe trait SCStreamOutput: NSObjectProtocol {
        #[optional]
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn did_output(&self, stream: &SCStream, sample: &CMSampleBuffer, kind: isize);
    }
);

extern_protocol!(
    pub(super) unsafe trait SCStreamDelegate: NSObjectProtocol {
        /// The stream ended by itself (someone stopped it in the menu bar, the screen went).
        #[optional]
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn did_stop(&self, stream: &SCStream, error: &NSError);
    }
);

extern_class!(
    /// Stills (macOS 14).
    #[unsafe(super(NSObject))]
    pub(super) struct SCScreenshotManager;
);

impl SCScreenshotManager {
    extern_methods!(
        #[unsafe(method(captureSampleBufferWithFilter:configuration:completionHandler:))]
        pub(super) fn capture(
            filter: &SCContentFilter,
            configuration: &SCStreamConfiguration,
            handler: Option<&DynBlock<dyn Fn(*mut CMSampleBuffer, *mut NSError)>>,
        );
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    pub(super) struct SCContentSharingPickerConfiguration;
);

impl SCContentSharingPickerConfiguration {
    extern_methods!(
        #[unsafe(method(new))]
        pub(super) fn new() -> Retained<Self>;

        #[unsafe(method(setAllowedPickerModes:))]
        pub(super) fn set_allowed_modes(&self, modes: usize);

        #[unsafe(method(setAllowsChangingSelectedContent:))]
        pub(super) fn set_allows_changing_selected_content(&self, allows: bool);
    );
}

extern_class!(
    /// macOS' own chooser of a screen or window (macOS 14). Used on the main queue only.
    #[unsafe(super(NSObject))]
    pub(super) struct SCContentSharingPicker;
);

impl SCContentSharingPicker {
    extern_methods!(
        #[unsafe(method(sharedPicker))]
        pub(super) fn shared() -> Retained<Self>;

        #[unsafe(method(setDefaultConfiguration:))]
        pub(super) fn set_default_configuration(
            &self,
            configuration: &SCContentSharingPickerConfiguration,
        );

        #[unsafe(method(setActive:))]
        pub(super) fn set_active(&self, active: bool);

        #[unsafe(method(addObserver:))]
        pub(super) fn add_observer(
            &self,
            observer: &ProtocolObject<dyn SCContentSharingPickerObserver>,
        );

        #[unsafe(method(removeObserver:))]
        pub(super) fn remove_observer(
            &self,
            observer: &ProtocolObject<dyn SCContentSharingPickerObserver>,
        );

        #[unsafe(method(present))]
        pub(super) fn present(&self);
    );
}

extern_protocol!(
    pub(super) unsafe trait SCContentSharingPickerObserver: NSObjectProtocol {
        #[unsafe(method(contentSharingPicker:didCancelForStream:))]
        unsafe fn did_cancel(&self, picker: &SCContentSharingPicker, stream: Option<&SCStream>);

        #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
        unsafe fn did_pick(
            &self,
            picker: &SCContentSharingPicker,
            filter: &SCContentFilter,
            stream: Option<&SCStream>,
        );

        #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
        unsafe fn did_fail(&self, error: &NSError);
    }
);
