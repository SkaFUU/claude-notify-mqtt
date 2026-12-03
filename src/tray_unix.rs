//! macOS/Linux event loop for the tray program (tao). Settings are edited in
//! the config file; the program notices changes and applies them.

use crate::config;
use crate::tray::{Action, App, UiEvent};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::MenuEvent;

/// Writes the settings file if missing and opens it in the default editor.
fn open_settings(cfg: &config::Config) {
    if !config::exists() {
        config::save(cfg);
    }
    crate::platform::open_file(&config::path());
}

/// `wait`: started by an update – the old version may still be ending.
pub fn run(wait: bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let bound = loop {
        match crate::ipc::bind_or_running() {
            Ok(b) => break b,
            Err(()) if wait && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(250)),
            Err(()) => {
                eprintln!("{}: already running", crate::APP_NAME);
                return;
            }
        }
    };
    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UiEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory); // no Dock icon
    }
    let proxy = Arc::new(Mutex::new(event_loop.create_proxy()));
    let post = {
        let proxy = proxy.clone();
        move |ev: UiEvent| {
            if let Ok(p) = proxy.lock() {
                let _ = p.send_event(ev);
            }
        }
    };
    let post = Arc::new(post);

    {
        let post = post.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| post(UiEvent::Menu(e.id.0.clone()))));
    }
    {
        let post = post.clone();
        crate::ipc::serve(bound, move |mut m| {
            if m.ev == "stop" && m.last_assistant_message.is_empty() && !m.transcript_path.is_empty() {
                std::thread::sleep(Duration::from_millis(300));
                m.last_assistant_message = crate::text::last_assistant_text(&m.transcript_path).unwrap_or_default();
            }
            post(UiEvent::Hook(m));
        });
    }
    {
        // settings file edited in an editor -> reload
        let post = post.clone();
        crate::tray::watch_config(move |ev| post(ev));
    }

    let mut app: Option<App> = None;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // the tray icon must be created once the loop runs (GTK / AppKit ready)
            Event::NewEvents(StartCause::Init) => {
                let p = post.clone();
                let a = App::new(move |ev| p(ev));
                if a.needs_login() {
                    open_settings(&a.cfg);
                }
                app = Some(a);
            }
            Event::UserEvent(ev) => {
                if let Some(a) = app.as_mut() {
                    match a.handle(ev) {
                        Action::OpenSettings => open_settings(&a.cfg),
                        Action::Quit => {
                            a.shutdown();
                            crate::ipc::cleanup();
                            app = None;
                            *control_flow = ControlFlow::Exit;
                        }
                        Action::Restart(exe) => {
                            a.shutdown();
                            crate::ipc::cleanup();
                            crate::tray::start_new_version(&exe);
                            app = None;
                            *control_flow = ControlFlow::Exit;
                        }
                        Action::None => {}
                    }
                }
            }
            _ => {}
        }
    });
}
