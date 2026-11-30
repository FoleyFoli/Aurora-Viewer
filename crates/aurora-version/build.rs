mod build_support;
mod git_watch;

use std::path::Path;

use git_watch::git;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_support.rs");
    println!("cargo:rerun-if-changed=git_watch.rs");
    println!("cargo:rerun-if-changed=../../ARRANGE_VERSION");
    println!("cargo:rerun-if-env-changed=AURORA_VERSION_TAG");
    println!("cargo:rerun-if-env-changed=AURORA_UPDATE_TEST_VERSION");
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo supplies CARGO_MANIFEST_DIR");
    let root = Path::new(&manifest).join("../..");

    // A kit extracted inside another repository has no commit of its own.
    let commit = if root.join(".git").exists() {
        for path in git_watch::watch_list(&root) {
            println!("cargo:rerun-if-changed={}", path.display());
        }
        git(&root, &["rev-parse", "--short=9", "HEAD"])
    } else {
        None
    };

    // The same Scene Builder release identity ships in the source archive and the fork.
    let arrange_tag = include_str!("../../ARRANGE_VERSION").trim();
    let tag = std::env::var("AURORA_VERSION_TAG").ok();
    if let Some(requested) = tag.as_deref()
        && requested != arrange_tag
    {
        panic!("AURORA_VERSION_TAG {requested:?} conflicts with ARRANGE_VERSION {arrange_tag:?}");
    }
    let fixture = std::env::var("AURORA_UPDATE_TEST_VERSION").ok();
    if fixture.is_some() && (std::env::var("PROFILE").as_deref() != Ok("debug") || tag.is_some()) {
        panic!("Update fixtures require a dev build without AURORA_VERSION_TAG");
    }
    // Two disposable installations exercise real version-to-version replacement
    // without creating Git tags or publishing releases. Such binaries refuse
    // normal startup; aurora-updater requires an isolated loopback fixture.
    let version = build_support::resolve(Some(fixture.as_deref().unwrap_or(arrange_tag)), None, 0, None)
        .unwrap_or_else(|error| panic!("Cannot determine Aurora's version: {error}"));
    println!(
        "cargo:rustc-env=AURORA_UPDATE_TEST_BUILD={}",
        if fixture.is_some() { "1" } else { "0" }
    );
    println!("cargo:rustc-env=AURORA_COMPILED_VERSION={}", version.display);
    println!("cargo:rustc-env=AURORA_LOGIN_VERSION={}", version.login);
    println!("cargo:rustc-env=AURORA_BUILD_COMMIT={}", commit.as_deref().unwrap_or("unknown"));
    // `links` metadata, read by aurora-viewer's build script as
    // DEP_AURORA_VERSION_DISPLAY / _NUMERIC (version block of the exe).
    println!("cargo:display={}", version.display);
    let windows_version = if fixture.is_some() {
        version.login
    } else {
        // Windows inventories compare the packed numeric fields. Use the Scene Builder
        // build in their final component while retaining Aurora's SL login number.
        let (_, build) = arrange_tag
            .rsplit_once(".scene-builder.")
            .expect("ARRANGE_VERSION must end in .scene-builder.<build>");
        let build: u16 = build.parse().expect("the Scene Builder build must be a number from 0 to 65535");
        let (upstream, _) = version.login.rsplit_once('.').expect("four numeric login components");
        format!("{upstream}.{build}")
    };
    println!("cargo:numeric={windows_version}");
}
