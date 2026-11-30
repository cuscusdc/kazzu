//! Demonstração Android da interface Kazzu Universal com catálogo independente.

#[cfg(target_os = "android")]
mod demo {
    use slint::android::android_activity::AndroidApp;
    use slint::{ComponentHandle, PhysicalSize};

    slint::include_modules!();
    thread_local! {
        static WINDOW: std::cell::RefCell<Option<slint::Weak<AppWindow>>> = const { std::cell::RefCell::new(None) };
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_app_kazzu_universal_demo_DemoActivity_nativeMediaAction(
        mut env: jni::JNIEnv<'_>, _class: jni::objects::JClass<'_>,
        action: jni::objects::JString<'_>, position_ms: jni::sys::jlong,
    ) {
        let Ok(action) = env.get_string(&action) else { return };
        let action: String = action.into();
        let _ = slint::invoke_from_event_loop(move || WINDOW.with(|slot| {
            if let Some(window) = slot.borrow().as_ref().and_then(slint::Weak::upgrade) {
                let session = window.global::<Session>();
                match action.as_str() {
                    "play" => session.set_playing(true),
                    "pause" => session.set_playing(false),
                    "next" => session.invoke_next(),
                    "previous" => session.invoke_previous(),
                    "seek" => session.set_position((position_ms as f32 / 1000.0).clamp(0.0, session.get_track().duration as f32)),
                    "stop" => { session.set_playing(false); session.set_position(0.0); }
                    _ => (),
                }
            }
        }));
    }

    fn publish(app: &AndroidApp, window: &AppWindow) {
        let result = (|| -> jni::errors::Result<()> {
            // AndroidApp keeps the Activity and VM references alive through this call.
            let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
            let mut env = vm.attach_current_thread()?;
            env.with_local_frame(8, |env| {
                let activity = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
                let session = window.global::<Session>();
                let track = session.get_track();
                let title = env.new_string(track.title.as_str())?;
                let artist = env.new_string(track.artist.as_str())?;
                use jni::objects::JValue;
                env.call_method(activity, "updatePlayback", "(Ljava/lang/String;Ljava/lang/String;JJZ)V", &[
                    JValue::Object(&title), JValue::Object(&artist),
                    JValue::Long(track.duration as i64 * 1000),
                    JValue::Long((session.get_position() * 1000.0) as i64),
                    JValue::Bool(session.get_playing() as u8),
                ])?;
                Ok(())
            }).inspect_err(|_| { let _ = env.exception_clear(); })
        })();
        if let Err(error) = result { log::warn!("Sessão de mídia: {error}"); }
    }


    #[unsafe(no_mangle)]
    fn android_main(app: AndroidApp) {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("kazzu-demo"),
        );

        if let Err(error) = run(app) {
            log::error!("Não foi possível abrir a demo: {error}");
        }
    }

    fn run(app: AndroidApp) -> Result<(), Box<dyn std::error::Error>> {
        slint::android::init(app.clone())?;
        let window = AppWindow::new()?;
        let rect = app.content_rect();
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        if width > 0 && height > 0 {
            window
                .window()
                .set_size(PhysicalSize::new(width as u32, height as u32));
        }
        // Diagnostics are enabled only by an explicit QA launch intent, never for normal use.
        let qa_enabled = (|| -> jni::errors::Result<bool> {
            let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
            let mut env = vm.attach_current_thread()?;
            let activity = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
            env.call_method(activity, "isQaEnabled", "()Z", &[])?.z()
        })().unwrap_or(false);
        if qa_enabled {
            window.on_qa_state(|state| log::info!("QA_STATE {state}"));
        }
        WINDOW.with(|slot| *slot.borrow_mut() = Some(window.as_weak()));
        let weak = window.as_weak();
        let media_timer = slint::Timer::default();
        media_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(500), move || {
            if let Some(window) = weak.upgrade() { publish(&app, &window); }
        });
        window.run()?;
        media_timer.stop();
        WINDOW.with(|slot| *slot.borrow_mut() = None);
        Ok(())
    }
}
