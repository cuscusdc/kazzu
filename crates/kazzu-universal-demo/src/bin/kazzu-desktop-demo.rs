#[cfg(not(target_os = "android"))]
slint::include_modules!();

#[cfg(not(target_os = "android"))]
fn main() -> Result<(), slint::PlatformError> {
    use slint::ComponentHandle;

    let window = AppWindow::new()?;
    window.set_preview_desktop(true);
    window.run()
}

#[cfg(target_os = "android")]
fn main() {}
