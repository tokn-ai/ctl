// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
  #[cfg(windows)]
  if let Some(code) = ctmux_app_lib::ssh_askpass_exit_code() {
    std::process::exit(code);
  }
  match std::env::args_os().nth(1).as_deref() {
    Some(flag) if flag == "--version" || flag == "-V" => {
      let build = ctmux_app_lib::DesktopBuildInfo::current();
      println!("ctmux-app {} (built {})", build.version, build.built_at);
    }
    Some(flag) if flag == "--build-info" => {
      let build = ctmux_app_lib::DesktopBuildInfo::current();
      println!(
        "{}",
        serde_json::to_string(&build).expect("desktop build metadata serializes")
      );
    }
    _ => ctmux_app_lib::run(),
  }
}
