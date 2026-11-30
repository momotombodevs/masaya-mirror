//! Random numbers from the system's cryptographic generator.

unsafe extern "C" {
    fn arc4random_uniform(upper_bound: u32) -> u32;
}

/// A uniform random number in `0..upper`.
pub(crate) fn random_below(upper: u32) -> u32 {
    // SAFETY: `arc4random_uniform` takes any bound and has no preconditions.
    unsafe { arc4random_uniform(upper) }
}
