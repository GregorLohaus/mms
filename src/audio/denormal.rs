//! Numbers too small for the float format's usual form (denormals) are slow on many processors: a
//! filter or reverb tail dying away to silence would spend most of its time on them. The thread that
//! renders treats them as zero instead.

/// Has this thread's floating point flush denormals to zero, results and inputs alike.
pub fn flush_to_zero() {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: sets the FZ bit of FPCR, the control register for this thread's floating point; it
    // changes only how values below the smallest normal are treated.
    unsafe {
        let mut fpcr: u64;
        std::arch::asm!("mrs {}, fpcr", out(reg) fpcr);
        std::arch::asm!("msr fpcr, {}", in(reg) fpcr | 1 << 24);
    }
    #[cfg(target_arch = "x86_64")]
    // SAFETY: sets MXCSR's flush-to-zero and denormals-are-zero bits, for this thread's SSE floating
    // point; it changes only how values below the smallest normal are treated.
    unsafe {
        let mut csr = 0u32;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut csr);
        csr |= 0x8040;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &csr);
    }
}

#[cfg(test)]
mod tests {
    use std::hint::black_box;

    #[test]
    fn below_the_smallest_normal_is_zero() {
        std::thread::spawn(|| {
            assert!(black_box(f64::MIN_POSITIVE) / black_box(4.0) > 0.0, "a denormal, before");
            super::flush_to_zero();
            assert_eq!(black_box(f64::MIN_POSITIVE) / black_box(4.0), 0.0);
            assert_eq!(black_box(f32::MIN_POSITIVE) / black_box(4.0), 0.0);
        })
        .join()
        .unwrap();
    }
}
