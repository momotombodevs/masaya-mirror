//! Calling CoreMedia, CoreVideo and AVFoundation as Rust: status codes and "Create" functions as
//! `Result`s, sample buffers from bytes, and Objective-C exceptions caught where they are raised
//! instead of aborting the process.

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFRetained, Type};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo,
    kCMBlockBufferAssureMemoryNowFlag,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CmError {
    #[error("{call} failed with status {status}")]
    Status { call: &'static str, status: i32 },
    /// A call that reports no status gave nothing back.
    #[error("{0} failed")]
    Failed(&'static str),
    #[error("{call} raised {reason}")]
    Exception { call: &'static str, reason: String },
}

/// `Ok` for `noErr`, else the call and its status.
pub(crate) fn check(call: &'static str, status: i32) -> Result<(), CmError> {
    if status == 0 {
        Ok(())
    } else {
        Err(CmError::Status { call, status })
    }
}

/// The object a "Create" function made: `make` calls it with the out pointer it writes to and
/// returns its status. The caller owns the reference it returns.
pub(crate) fn create<T: Type>(
    call: &'static str,
    make: impl FnOnce(NonNull<*mut T>) -> i32,
) -> Result<CFRetained<T>, CmError> {
    let mut out: *mut T = ptr::null_mut();
    check(call, make(NonNull::from(&mut out)))?;
    let out = NonNull::new(out).ok_or(CmError::Failed(call))?;
    // SAFETY: a "Create" function succeeded and wrote a +1 reference.
    Ok(unsafe { CFRetained::from_raw(out) })
}

/// A sample buffer of `samples` samples of `sample_size` bytes each, holding a copy of `bytes`
/// (which the caller can reuse at once), shown as `timing` says or as soon as it is decoded.
pub(crate) fn sample_buffer(
    bytes: &[u8],
    format: &CMFormatDescription,
    samples: isize,
    sample_size: usize,
    timing: Option<CMSampleTimingInfo>,
) -> Result<CFRetained<CMSampleBuffer>, CmError> {
    let first = bytes
        .first()
        .ok_or(CmError::Failed("CMBlockBufferReplaceDataBytes"))?;
    let block = create("CMBlockBufferCreateWithMemoryBlock", |out| {
        // SAFETY: no memory block given, so CoreMedia allocates `bytes.len()` bytes.
        unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                ptr::null_mut(),
                bytes.len(),
                None,
                ptr::null(),
                0,
                bytes.len(),
                kCMBlockBufferAssureMemoryNowFlag,
                out,
            )
        }
    })?;
    // SAFETY: the block holds exactly `bytes.len()` bytes, all of them copied from `bytes`.
    let status = unsafe {
        CMBlockBuffer::replace_data_bytes(
            NonNull::from(first).cast::<c_void>(),
            &block,
            0,
            bytes.len(),
        )
    };
    check("CMBlockBufferReplaceDataBytes", status)?;
    create("CMSampleBufferCreateReady", |out| {
        // SAFETY: `samples` samples of `sample_size` bytes in the block, one timing entry for
        // all of them or none.
        unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(format),
                samples,
                usize::from(timing.is_some()) as _,
                timing.as_ref().map_or(ptr::null(), ptr::from_ref),
                1,
                &sample_size,
                out,
            )
        }
    })
}

/// Runs `body`, an Objective-C call that may raise (AVFoundation raises on a call it finds out of
/// order): the exception becomes an error, where uncaught it would abort the app.
pub(crate) fn objc_try<R>(call: &'static str, body: impl FnOnce() -> R) -> Result<R, CmError> {
    objc2::exception::catch(AssertUnwindSafe(body)).map_err(|exception| CmError::Exception {
        call,
        reason: exception.map_or_else(|| "nil".to_owned(), |exception| exception.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use objc2::rc::Retained;
    use objc2_foundation::{NSArray, NSObject};

    use super::*;

    #[test]
    fn an_objective_c_exception_is_an_error_not_an_abort() {
        let empty: Retained<NSArray<NSObject>> = NSArray::new();
        let raised = objc_try("objectAtIndex:", || empty.objectAtIndex(3));
        assert!(
            matches!(
                raised,
                Err(CmError::Exception {
                    call: "objectAtIndex:",
                    ..
                })
            ),
            "{raised:?}"
        );
        assert_eq!(objc_try("count", || empty.count()).unwrap(), 0);
    }
}
