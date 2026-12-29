//! WebKitGTK needs an application decision for getUserMedia. Never grant
//! camera, display or remote-page access through the voiceover prompt.
use gtk::prelude::{Cast, DialogExt, GtkWindowExt, WidgetExt};
use webkit2gtk::{
    PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, UserMediaPermissionRequestExt,
    WebView, WebViewExt,
};

fn editor_uri(uri: &str) -> bool {
    // WebKitGTK preserves Tauri's bare launch URI. Keep the slash on
    // the path prefix so a different host cannot share this permission.
    uri == "tauri://localhost"
        || uri.starts_with("tauri://localhost/")
        || (cfg!(debug_assertions) && uri.starts_with("http://127.0.0.1:1420/"))
}

fn editor_page(view: &WebView) -> bool {
    view.uri().as_deref().is_some_and(editor_uri)
}

#[test]
fn only_local_editor_pages_can_prompt() {
    for uri in [
        "tauri://localhost",
        "tauri://localhost/",
        "tauri://localhost/index.html",
    ] {
        assert!(editor_uri(uri), "{uri}");
    }
    for uri in [
        "tauri://localhost.invalid/",
        "tauri://localhost@other/",
        "tauri://localhost:4040/",
        "https://localhost/",
    ] {
        assert!(!editor_uri(uri), "{uri}");
    }
}

pub fn install(view: &WebView) {
    if let Some(settings) = WebViewExt::settings(view) {
        settings.set_enable_media_stream(true);
    }
    view.connect_permission_request(|view, request| {
        let Some(media) = request.downcast_ref::<UserMediaPermissionRequest>() else {
            return false;
        };
        if !editor_page(view) || !media.is_for_audio_device() || media.is_for_video_device() {
            request.deny();
            return true;
        }
        let parent = view
            .toplevel()
            .and_then(|w| w.downcast::<gtk::Window>().ok());
        let prompt = gtk::MessageDialog::new(
            parent.as_ref(),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            gtk::MessageType::Question,
            gtk::ButtonsType::None,
            "Allow OVP Studio to use your microphone for this voiceover?",
        );
        prompt.add_button("Cancel", gtk::ResponseType::Cancel);
        prompt.add_button("Allow", gtk::ResponseType::Accept);
        prompt.set_default_response(gtk::ResponseType::Cancel);
        // Closing a GTK dialog can emit a second response. Decide exactly once.
        let pending = std::cell::Cell::new(Some(request.clone()));
        let view = view.clone();
        prompt.connect_response(move |dialog, response| {
            let Some(request) = pending.take() else {
                return;
            };
            if response == gtk::ResponseType::Accept && editor_page(&view) {
                request.allow();
            } else {
                request.deny();
            }
            if response != gtk::ResponseType::DeleteEvent {
                dialog.close();
            }
        });
        prompt.show();
        true
    });
}

#[test]
#[ignore = "requires the isolated X display and panel bundle from scripts/verify_webkit.py"]
fn webkit_editor_panels() {
    use gtk::prelude::{Cast, ContainerExt, DialogExt, GtkWindowExt, WidgetExt};
    use gtk::{gio, glib};
    use std::cell::Cell;
    use std::rc::Rc;
    use webkit2gtk::{
        AutoplayPolicy, SecurityManagerExt, SettingsExt, URISchemeRequestExt, WebContextExt,
        WebView, WebViewExt, WebsitePolicies,
    };

    // Exercise the production handler. WebKit rejects scripted retries after
    // Cancel, so send a real key event to the test window on the private Xvfb.
    let script = std::fs::read(std::env::var("OVP_PANEL_JS").unwrap()).unwrap();
    let policy = std::env::var("OVP_CSP").unwrap();
    let page = format!(
        r#"<!doctype html><meta http-equiv="Content-Security-Policy" content="{}"><main></main><script src="/panel.js"></script>"#,
        glib::markup_escape_text(&policy)
    );
    gtk::init().unwrap();
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    let view = WebView::builder()
        .website_policies(
            &WebsitePolicies::builder()
                .autoplay(AutoplayPolicy::Allow)
                .build(),
        )
        .build();
    window.set_title("OVP microphone test");
    window.add(&view);
    window.show_all();
    WebViewExt::settings(&view)
        .unwrap()
        .set_enable_mock_capture_devices(true);
    install(&view);
    let context = WebViewExt::context(&view).unwrap();
    context
        .security_manager()
        .unwrap()
        .register_uri_scheme_as_secure("tauri");
    context.register_uri_scheme("tauri", move |req| {
        let (data, mime) = if req.path().as_deref() == Some("/panel.js") {
            (script.as_slice(), "application/javascript")
        } else {
            (page.as_bytes(), "text/html")
        };
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(data));
        req.finish(&stream, data.len() as i64, Some(mime));
    });
    // Decline once, then accept the retry and any subsequent recordings.
    let prompts = Rc::new(Cell::new(0));
    let answered = prompts.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        for widget in gtk::Window::list_toplevels() {
            if let Some(prompt) = widget
                .downcast_ref::<gtk::MessageDialog>()
                .filter(|d| d.is_visible())
            {
                answered.set(answered.get() + 1);
                prompt.response(if answered.get() == 1 {
                    gtk::ResponseType::Cancel
                } else {
                    gtk::ResponseType::Accept
                });
            }
        }
        glib::ControlFlow::Continue
    });
    view.connect_title_notify(move |view| {
        if view.title().as_deref() == Some("Retry voiceover") {
            window.present();
            view.grab_focus();
            let key = std::process::Command::new("xdotool")
                .args([
                    "search",
                    "--onlyvisible",
                    "--name",
                    "^OVP microphone test$",
                    "windowfocus",
                    "--sync",
                    "key",
                    "space",
                ])
                .status();
            if !key.is_ok_and(|status| status.success()) {
                eprintln!("Could not send the microphone retry key to the test window");
                gtk::main_quit();
            }
            return;
        }
        if view
            .title()
            .is_some_and(|t| t.starts_with("OK ") || t.starts_with("FAILED "))
        {
            gtk::main_quit();
        }
    });
    glib::timeout_add_seconds_local_once(40, gtk::main_quit);
    view.load_uri("tauri://localhost");
    gtk::main();
    let title = view.title().unwrap_or_default();
    println!(
        "Loaded {:?}, GTK prompts: {}, {}",
        view.uri(),
        prompts.get(),
        title
    );
    assert!(
        title.starts_with("OK "),
        "WebKit timed out or failed: {title}"
    );
    assert!(prompts.get() >= 2, "WebKit skipped the microphone prompt");
}
