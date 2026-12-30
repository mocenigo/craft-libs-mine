//! The egui fork the library is built with, and the check that an app's lockfile uses it.

/// The egui fork the library is built and tested with. Apps patch egui to exactly this.
pub const GIT: &str = "https://github.com/mocenigo/egui-mine.git";
/// The commit of [`GIT`]: merge of egui#55 (with_panel) and egui#67 (Metal layer anchored during
/// live resize, the wobble half of the fix) — branch wobble-with-panel-20261231.
pub const REV: &str = "809dd66c2b583fa274f6a26c0e5777d286ac86a1";

/// The winit fork that egui-winit at [`REV`] is built with. Apps patch winit to exactly this.
pub const WINIT_GIT: &str = "https://github.com/mocenigo/winit-mine.git";
/// The commit of [`WINIT_GIT`], including `with_tool_window`, the X11 `with_skip_taskbar` and macOS
/// `with_panel` (winit#42) and the AppKit display-pass redraw (winit#50, the wobble half) — merge of
/// both PR heads, branch wobble-with-panel-20261231.
pub const WINIT_REV: &str = "ddb344d0cfdce7bb0e9c2a521e46efd0518be707";

/// The egui-family packages an app takes from the fork. The workspace's `[patch.crates-io]` names
/// [`GIT`] for the ones its own crate graph uses.
pub const PACKAGES: &[&str] = &[
    "ecolor",
    "eframe",
    "egui",
    "egui-wgpu",
    "egui-winit",
    "egui_demo_lib",
    "egui_extras",
    "egui_glow",
    "egui_inspection",
    "egui_kittest",
    "egui_system_font_provider",
    "emath",
    "epaint",
    "epaint_default_fonts",
];

/// Checks an app's Cargo.lock: every egui-family package must come from [`GIT`] at [`REV`], winit
/// must come from [`WINIT_GIT`] at [`WINIT_REV`], and none from crates.io. Err lists each package
/// and the source it has.
pub fn check_lockfile(lock: &str) -> Result<(), String> {
    let doc: toml::Table = lock.parse().map_err(|e| format!("Cargo.lock does not parse: {e}"))?;
    let expected = format!("git+{GIT}?rev={REV}#{REV}");
    let expected_winit = format!("git+{WINIT_GIT}?rev={WINIT_REV}#{WINIT_REV}");
    let mut bad = Vec::new();
    let packages = doc.get("package").and_then(|p| p.as_array()).map_or(&[][..], Vec::as_slice);
    for package in packages {
        let Some(name) = package.get("name").and_then(|n| n.as_str()) else { continue };
        let wanted = if name == "winit" {
            &expected_winit
        } else if PACKAGES.contains(&name) {
            &expected
        } else {
            continue;
        };
        let source = package.get("source").and_then(|s| s.as_str()).unwrap_or("(a path)");
        if source != wanted {
            let version = package.get("version").and_then(|v| v.as_str()).unwrap_or("?");
            bad.push(format!("  {name} {version}: {source}"));
        }
    }
    if bad.is_empty() {
        return Ok(());
    }
    Err(format!(
        "egui packages must come from {GIT} at {REV} and winit from {WINIT_GIT} at {WINIT_REV}; patch them in the workspace's [patch.crates-io]:\n{}",
        bad.join("\n")
    ))
}
