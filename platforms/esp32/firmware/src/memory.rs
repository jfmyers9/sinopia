//! ESP-IDF memory probes.
use esp_idf_sys as sys;

pub fn psram_size() -> usize {
    // SAFETY: ESP-IDF startup has completed. The query returns 0 if unavailable.
    unsafe { sys::esp_psram_get_size() }
}

#[cfg(not(feature = "x4-inspect"))]
pub fn in_psram(bytes: &[u8]) -> bool {
    // SAFETY: The slice stays live for this synchronous address classification.
    unsafe { sys::esp_ptr_external_ram(bytes.as_ptr().cast()) }
}

fn heap(caps: u32) -> sys::multi_heap_info_t {
    let mut info = sys::multi_heap_info_t::default();
    // SAFETY: IDF writes the snapshot to a valid, exclusive output pointer.
    unsafe { sys::heap_caps_get_info(&mut info, caps | sys::MALLOC_CAP_8BIT) };
    info
}

// The 48,000-byte spare must also pass the board's PSRAM address check.
// Leave room for a separate chapter index decoder and foreground reads.
#[cfg(feature = "x4-daily")]
pub fn prerender_memory_available() -> bool {
    let external = heap(sys::MALLOC_CAP_SPIRAM);
    external.largest_free_block >= 128 * 1024 && external.total_free_bytes >= 512 * 1024
}

// Grayscale decode is optional. Leave space for reader state, decoder
// scratch, the compressed input and the next display allocation.
#[cfg(feature = "x4-daily")]
pub fn cover_memory_available() -> bool {
    let external = heap(sys::MALLOC_CAP_SPIRAM);
    external.largest_free_block >= 1_600_000 && external.total_free_bytes >= 2_500_000
}

pub fn checkpoint(stage: &str) {
    checkpoint_sample(stage);
}

// Reuse the serial probe. No second heap walk for diagnostic recording.
pub fn checkpoint_sample(stage: &str) -> [u32; 4] {
    let internal = heap(sys::MALLOC_CAP_INTERNAL);
    let external = heap(sys::MALLOC_CAP_SPIRAM);
    // SAFETY: Called from app_main after the scheduler starts. NULL selects
    // the current task. ESP-IDF reports unused stack in bytes.
    let stack = unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) };
    let sample = [
        internal.total_free_bytes as u32,
        internal.largest_free_block as u32,
        external.total_free_bytes as u32,
        stack,
    ];
    for (pool, info) in [("internal", internal), ("psram", external)] {
        println!(
            "MEM stage={stage} pool={pool} free={} min_free={} largest={} stack_min_free={stack}",
            info.total_free_bytes, info.minimum_free_bytes, info.largest_free_block
        );
    }
    sample
}

// Connected firmware scopes the global IDF monitor to the exclusive
// station lifetime. Otherwise a low mark from a previous send masks
// whether the next send recovered. The worker stack is already allocated.
#[cfg(feature = "x4-connected")]
pub struct SyncWindow {
    started: std::time::Instant,
    monitoring: bool,
}

#[cfg(feature = "x4-connected")]
pub fn sync_window() -> SyncWindow {
    // SAFETY: Only the worker holding the station lock starts a window.
    let monitoring =
        unsafe { sys::heap_caps_monitor_local_minimum_free_size_start() == sys::ESP_OK };
    SyncWindow {
        started: std::time::Instant::now(),
        monitoring,
    }
}

#[cfg(feature = "x4-connected")]
impl Drop for SyncWindow {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed().as_millis();
        // SAFETY: Stop only our successful start, after sync-released
        // captured the final local minima and before unlocking the station.
        let measured = self.monitoring
            && unsafe { sys::heap_caps_monitor_local_minimum_free_size_stop() == sys::ESP_OK };
        println!("X4 sync-window ms={elapsed} measured={measured}");
    }
}

/// Scope the heap low-water marks to this run, excluding startup.
pub fn measure<T>(run: impl FnOnce() -> T) -> T {
    #[cfg(not(feature = "x4-connected"))]
    // SAFETY: This single-threaded diagnostic is the only owner of the IDF
    // monitor. Pair start and stop even when the closure returns an error.
    unsafe {
        sys::esp!(sys::heap_caps_monitor_local_minimum_free_size_start()).unwrap()
    };
    checkpoint("baseline");
    let result = run();
    checkpoint("released");
    #[cfg(not(feature = "x4-connected"))]
    unsafe {
        sys::esp!(sys::heap_caps_monitor_local_minimum_free_size_stop()).unwrap()
    };
    result
}
