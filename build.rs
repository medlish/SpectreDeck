//! Builds Rubber Band (Master Tempo) and puts the icon into the Windows program.
fn main() {
    println!("cargo:rerun-if-changed=third_party/rubberband");
    let mut b = cc::Build::new();
    b.cpp(true).std("c++14").include("third_party/rubberband").file("third_party/rubberband/single/RubberBandSingle.cpp").define("RUBBERBAND_STATIC", None).warnings(false).opt_level(3)
        .flag_if_supported("-ffast-math").flag_if_supported("/fp:fast").flag_if_supported("/EHsc");
    if std::env::var("TARGET").map_or(false, |t| t.contains("windows-gnu")) { b.cpp_link_stdlib_static(true); }
    b.compile("rubberband");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    let mut r = winresource::WindowsResource::new();
    if !cfg!(windows) { r.set_windres_path("x86_64-w64-mingw32-windres").set_ar_path("x86_64-w64-mingw32-ar"); }
    r.set_icon("assets/icon.ico").set("ProductName", "SpectreDeck").set("FileDescription", "SpectreDeck");
    if let Err(e) = r.compile() { println!("cargo:warning=No program icon: {e}"); }
}
