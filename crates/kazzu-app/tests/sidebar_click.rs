use kazzu_app::ui::{AppWindow, Page, Session, Theme};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};
use std::rc::Rc;

struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl slint::platform::Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn sidebar_navigates_on_the_first_click() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = AppWindow::new().unwrap();
    ui.global::<Theme>().set_reduce_motion(true);
    window.set_size(PhysicalSize::new(1200, 800));
    ui.show().unwrap();
    let mut pixels =
        vec![slint::platform::software_renderer::PremultipliedRgbaColor::default(); 1200 * 800];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1200);
    });
    let session = ui.global::<Session>();
    let click = |y| {
        let position = LogicalPosition::new(44.0, y);
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
    };
    click(188.0);
    assert_eq!(session.get_page(), Page::Explore);
    click(232.0);
    assert_eq!(session.get_page(), Page::Library);
    assert_eq!(session.get_library_filter(), 0);
    click(292.0);
    assert_eq!(session.get_page(), Page::Library);
    assert_eq!(session.get_library_filter(), 3);
    click(336.0);
    assert_eq!(session.get_page(), Page::Library);
    assert_eq!(session.get_library_filter(), 1);
    click(144.0);
    assert_eq!(session.get_page(), Page::Home);
}
