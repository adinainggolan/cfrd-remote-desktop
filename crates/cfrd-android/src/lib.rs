#![cfg(target_os = "android")]

use cfrd_client::app::CfrdApp;
use cfrd_client::{init_tls_provider, PlatformHooks};
use winit::platform::android::activity::AndroidApp;
use winit::platform::android::EventLoopBuilderExtAndroid;

#[no_mangle]
pub fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("CFRD"),
    );

    init_tls_provider();

    let config_dir = app.internal_data_path();
    let kb_app = app.clone();
    let inset_app = app.clone();
    let hooks = PlatformHooks {
        config_dir,
        set_soft_keyboard: Some(Box::new(move |show| {
            if show {
                kb_app.show_soft_input(true);
            } else {
                kb_app.hide_soft_input(true);
            }
        })),
        get_safe_insets: Some(Box::new(move || {
            let Some(win) = inset_app.native_window() else {
                return [0.0; 4];
            };
            let w = win.width();
            let h = win.height();
            if w <= 0 || h <= 0 {
                return [0.0; 4];
            }
            let cr = inset_app.content_rect();
            if cr.right <= cr.left || cr.bottom <= cr.top {
                return [0.0; 4];
            }
            let left = cr.left.max(0) as f32;
            let top = cr.top.max(0) as f32;
            let right = (w - cr.right).max(0) as f32;
            let bottom = (h - cr.bottom).max(0) as f32;
            [left, top, right, bottom]
        })),
    };

    let mut native_options = eframe::NativeOptions {
        run_and_return: false,
        ..Default::default()
    };
    native_options.event_loop_builder = Some(Box::new(move |builder| {
        builder.with_android_app(app);
    }));

    if let Err(err) = eframe::run_native(
        "CFRD Remote Desktop",
        native_options,
        Box::new(move |cc| Ok(Box::new(CfrdApp::new_with_hooks(cc, hooks)))),
    ) {
        log::error!("CFRD Android eframe error: {err}");
    }
}
