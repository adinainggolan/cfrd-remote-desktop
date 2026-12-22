#![cfg(target_os = "android")]

use cfrd_client::app::CfrdApp;
use cfrd_client::{init_tls_provider, PlatformHooks};
use winit::platform::android::activity::{AndroidApp, WindowManagerFlags};
use winit::platform::android::EventLoopBuilderExtAndroid;

fn open_url_android(app: &AndroidApp, url: &str) {
    let vm_ptr = app.vm_as_ptr() as *mut jni::sys::JavaVM;
    let act_ptr = app.activity_as_ptr() as jni::sys::jobject;
    if vm_ptr.is_null() || act_ptr.is_null() {
        return;
    }
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(vm_ptr) }) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let Ok(jurl) = env.new_string(url) else {
        return;
    };
    let Ok(jaction) = env.new_string("android.intent.action.VIEW") else {
        return;
    };
    let Ok(uri_val) = env.call_static_method(
        "android/net/Uri",
        "parse",
        "(Ljava/lang/String;)Landroid/net/Uri;",
        &[jni::objects::JValue::Object(&jurl)],
    ) else {
        let _ = env.exception_clear();
        return;
    };
    let Ok(uri_obj) = uri_val.l() else {
        return;
    };
    let Ok(intent) = env.new_object(
        "android/content/Intent",
        "(Ljava/lang/String;Landroid/net/Uri;)V",
        &[
            jni::objects::JValue::Object(&jaction),
            jni::objects::JValue::Object(&uri_obj),
        ],
    ) else {
        let _ = env.exception_clear();
        return;
    };
    // FLAG_ACTIVITY_NEW_TASK (0x10000000)
    let _ = env.call_method(
        &intent,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[jni::objects::JValue::Int(0x1000_0000)],
    );
    let activity = unsafe { jni::objects::JObject::from_raw(act_ptr) };
    let res = env.call_method(
        &activity,
        "startActivity",
        "(Landroid/content/Intent;)V",
        &[jni::objects::JValue::Object(&intent)],
    );
    if res.is_err() {
        let _ = env.exception_clear();
    }
    // Never delete the NativeActivity global ref owned by android-activity
    std::mem::forget(activity);
}

fn set_immersive_fullscreen_android(app: &AndroidApp, enable: bool) {
    let vm_ptr = app.vm_as_ptr() as *mut jni::sys::JavaVM;
    let act_ptr = app.activity_as_ptr() as jni::sys::jobject;
    if vm_ptr.is_null() || act_ptr.is_null() {
        return;
    }
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(vm_ptr) }) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let activity = unsafe { jni::objects::JObject::from_raw(act_ptr) };
    let res = env.call_method(
        &activity,
        "setImmersiveFullscreen",
        "(Z)V",
        &[jni::objects::JValue::Bool(if enable { 1 } else { 0 })],
    );
    if res.is_err() {
        let _ = env.exception_clear();
    }
    std::mem::forget(activity);
}

#[no_mangle]
pub fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("CFRD"),
    );

    init_tls_provider();

    // Keep Android screen awake during remote desktop sessions
    app.set_window_flags(WindowManagerFlags::KEEP_SCREEN_ON, WindowManagerFlags::empty());

    let config_dir = app.internal_data_path();
    let kb_app = app.clone();
    let inset_app = app.clone();
    let fs_app = app.clone();
    let url_app = app.clone();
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
        set_fullscreen: Some(Box::new(move |enable| {
            if enable {
                fs_app.set_window_flags(WindowManagerFlags::FULLSCREEN, WindowManagerFlags::empty());
            } else {
                fs_app.set_window_flags(WindowManagerFlags::empty(), WindowManagerFlags::FULLSCREEN);
            }
            set_immersive_fullscreen_android(&fs_app, enable);
        })),
        open_url: Some(Box::new(move |url| {
            open_url_android(&url_app, url);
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
