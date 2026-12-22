//! Lists the displays as `Options::display` sees them.
use winit::{application::ApplicationHandler, event_loop::ActiveEventLoop};
struct List;
impl ApplicationHandler for List {
    fn resumed(&mut self, e: &ActiveEventLoop) {
        for m in e.available_monitors() {
            println!("{}, at {:?}", vc_ui::app::describe(&m), m.position());
        }
        e.exit()
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: winit::window::WindowId, _: winit::event::WindowEvent) {}
}
fn main() {
    winit::event_loop::EventLoop::new().unwrap().run_app(&mut List).unwrap()
}
