//! Keeping the heap small (glibc malloc). Every thread that allocates can
//! get an arena of its own, and freed memory in an arena is not handed back
//! to the system until something asks: with a dozen threads (Wayland,
//! D-Bus, `playerctl` and `pactl` readers, cover and library workers) that
//! is easily tens of MB that no one uses. Elsewhere these do nothing.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
extern "C" {
    fn mallopt(param: i32, value: i32) -> i32;
    fn malloc_trim(pad: usize) -> i32;
}

/// At start: at most two arenas (the threads share them; Leafy's threads
/// seldom allocate at the same time), and free blocks over 1 MiB at the
/// top of the heap go back to the system at once.
pub fn lean() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        const M_TRIM_THRESHOLD: i32 = -1;
        const M_ARENA_MAX: i32 = -8;
        mallopt(M_ARENA_MAX, 2);
        mallopt(M_TRIM_THRESHOLD, 1 << 20);
    }
}

/// After a big one-off job (a wallpaper decoded, a library read): give
/// back the memory it freed, in every arena.
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        malloc_trim(0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn trimming_after_a_big_free_keeps_working() {
        super::lean();
        let big = vec![7u8; 32 << 20];
        assert_eq!(big[123], 7);
        drop(big);
        super::trim();
        let again = vec![1u8; 1 << 20];
        assert_eq!(again.len(), 1 << 20);
    }
}
