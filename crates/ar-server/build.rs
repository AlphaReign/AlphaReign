//! Makes sure `web/dist` exists so the front end can be embedded, and records
//! the git commit the binary was built from.

use std::path::Path;
use std::process::Command;

fn main() {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    if !dist.join("index.html").exists() {
        std::fs::create_dir_all(&dist).expect("create web/dist");
        std::fs::write(
            dist.join("index.html"),
            "<!doctype html><title>AlphaReign</title><p>The front end is not built. Run <code>npm run build</code> in <code>web/</code>.</p>",
        )
        .expect("write placeholder index.html");
    }
    println!("cargo:rerun-if-changed=../../web/dist");

    // The Docker build has no .git folder: it is told the commit as AR_COMMIT.
    println!("cargo:rerun-if-env-changed=AR_COMMIT");
    let given = std::env::var("AR_COMMIT").ok().map(|c| c.trim().chars().take(7).collect::<String>());
    let commit = given.filter(|c| !c.is_empty()).unwrap_or_else(|| {
        Command::new("git")
            .args(["rev-parse", "--short", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_else(|| "unknown".into())
    });
    println!("cargo:rustc-env=AR_COMMIT={commit}");
    let head = Command::new("git")
        .args(["rev-parse", "--git-path", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "../../.git/HEAD".into());
    println!("cargo:rerun-if-changed={head}");
}
