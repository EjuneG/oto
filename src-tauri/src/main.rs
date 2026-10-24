#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if oto_lib::cli::maybe_run_cli() {
        return;
    }

    // On Linux Wayland sessions (Pop!_OS COSMIC / GNOME), default to X11/XWayland
    // backend so "The Deck" mini player's frameless transparency, always_on_top,
    // and screen (x, y) coordinate positioning behave identically to Electron.
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("GDK_BACKEND").is_none() {
            std::env::set_var("GDK_BACKEND", "x11");
        }
        std::env::set_var("NO_PROXY", "localhost,127.0.0.1,::1");
        std::env::set_var("no_proxy", "localhost,127.0.0.1,::1");
    }

    oto_lib::run()
}
