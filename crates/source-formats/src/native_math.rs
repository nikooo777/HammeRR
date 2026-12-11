#[cfg(target_arch = "x86_64")]
pub fn inverse_sqrt_refined(value: f32) -> f32 {
    use core::arch::x86_64::{_mm_cvtss_f32, _mm_rsqrt_ss, _mm_set_ss};

    // SSE is guaranteed by x86-64.
    let estimate = unsafe { _mm_cvtss_f32(_mm_rsqrt_ss(_mm_set_ss(value))) };
    let correction = (3.0 - (estimate * estimate) * value) * 0.5;
    estimate * correction
}
