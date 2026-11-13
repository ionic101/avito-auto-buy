fn main() {
  println!("cargo:rerun-if-changed=icons/icon.ico");
  println!("cargo:rerun-if-changed=icons/icon.png");
  println!("cargo:rerun-if-changed=icons/32x32.png");
  println!("cargo:rerun-if-changed=icons/128x128.png");
  let git_hash = std::process::Command::new("git")
    .args(["rev-parse", "--short", "HEAD"])
    .output()
    .ok()
    .and_then(|out| {
      if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
      } else {
        None
      }
    })
    .unwrap_or_default();
  println!("cargo:rustc-env=APP_GIT_HASH={git_hash}");

  tauri_build::build()
}
