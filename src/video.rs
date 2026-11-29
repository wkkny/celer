//! Inline video playback on macOS.
//!
//! GPUI has no video element, but it can draw CoreVideo pixel buffers with
//! `surface()`. AVFoundation decodes the file (in hardware) and plays the
//! sound; every frame we ask its video output for the current picture and
//! hand that buffer to GPUI.

use std::path::Path;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_av_foundation::{AVPlayer, AVPlayerItem, AVPlayerItemVideoOutput};
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_core_video::{CVPixelBuffer, kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

/// `'420f'`: bi-planar YCbCr 4:2:0, full range. The only format GPUI's
/// surface renderer accepts.
const PIXEL_FORMAT_420F: u32 = u32::from_be_bytes(*b"420f");

pub struct VideoPlayer {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Retained<AVPlayerItemVideoOutput>,
    frame: Option<Retained<CVPixelBuffer>>,
    looping: bool,
}

impl VideoPlayer {
    /// Starts playing `path`. GIF-style videos loop silently.
    pub fn play(path: &Path, looping: bool) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        unsafe {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            let item = AVPlayerItem::playerItemWithURL(&url, mtm);

            // CFString keys are toll-free bridged to NSString.
            let format_key: &NSString =
                &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString);
            let metal_key: &NSString =
                &*(kCVPixelBufferMetalCompatibilityKey as *const _ as *const NSString);
            let format = NSNumber::new_u32(PIXEL_FORMAT_420F);
            let metal = NSNumber::new_bool(true);
            let attributes: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_slices(
                &[format_key, metal_key],
                &[format.as_ref() as &AnyObject, metal.as_ref() as &AnyObject],
            );
            let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
                AVPlayerItemVideoOutput::alloc(),
                Some(&attributes),
            );
            item.addOutput(&output);

            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            if looping {
                player.setMuted(true);
            }
            player.play();
            Some(Self { player, item, output, frame: None, looping })
        }
    }

    /// The picture to show right now. Call once per frame while visible.
    pub fn frame(&mut self) -> Option<Retained<CVPixelBuffer>> {
        unsafe {
            let now = self.player.currentTime();
            if self.output.hasNewPixelBufferForItemTime(now) {
                let mut display_time = kCMTimeZero;
                if let Some(buffer) =
                    self.output.copyPixelBufferForItemTime_itemTimeForDisplay(now, &mut display_time)
                {
                    self.frame = Some(buffer);
                }
            }
            if self.looping && self.finished() {
                self.player.seekToTime(kCMTimeZero);
                self.player.play();
            }
        }
        self.frame.clone()
    }

    pub fn is_playing(&self) -> bool {
        unsafe { self.player.rate() != 0.0 }
    }

    pub fn toggle(&mut self) {
        unsafe {
            if self.is_playing() {
                self.player.pause();
            } else {
                if self.finished() {
                    self.player.seekToTime(kCMTimeZero);
                }
                self.player.play();
            }
        }
    }

    /// Playback position as a 0–1 fraction.
    pub fn progress(&self) -> f32 {
        let (position, duration) = unsafe { (seconds(self.player.currentTime()), seconds(self.item.duration())) };
        if duration > 0.0 { (position / duration).clamp(0.0, 1.0) as f32 } else { 0.0 }
    }

    /// Seconds remaining, for the time label.
    pub fn remaining(&self) -> u32 {
        let (position, duration) = unsafe { (seconds(self.player.currentTime()), seconds(self.item.duration())) };
        (duration - position).max(0.0).round() as u32
    }

    fn finished(&self) -> bool {
        let (position, duration) = unsafe { (seconds(self.player.currentTime()), seconds(self.item.duration())) };
        duration > 0.0 && position >= duration - 0.05
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        unsafe { self.player.pause() };
    }
}

fn seconds(time: CMTime) -> f64 {
    let s = unsafe { time.seconds() };
    if s.is_finite() { s } else { 0.0 }
}

/// The first frame of a video as a JPEG, for previews of GIFs and videos that
/// arrived without one. Runs off the main thread.
#[allow(deprecated)]
pub fn first_frame_jpeg(path: &Path) -> Option<Vec<u8>> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
    use objc2_core_foundation::CGSize;

    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize::new(320., 320.));
        let image = generator
            .copyCGImageAtTime_actualTime_error(kCMTimeZero, std::ptr::null_mut())
            .ok()?;
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
        let data =
            rep.representationUsingType_properties(NSBitmapImageFileType::JPEG, &NSDictionary::new())?;
        Some(data.to_vec())
    }
}
