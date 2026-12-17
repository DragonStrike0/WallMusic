use embed_manifest::manifest::{DpiAwareness, HeapType};
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        // supportedOS up to Windows 10/11 (needed for layered child windows), per-monitor DPI,
        // and the segment heap (lower memory use).
        embed_manifest(
            new_manifest("WallMusic")
                .dpi_awareness(DpiAwareness::PerMonitorV2)
                .heap_type(HeapType::SegmentHeap),
        )
        .expect("unable to embed manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
