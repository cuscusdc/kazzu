use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use kazzu_app::app::{App, Options};
use kazzu_app::ui::{AppState, LyricsState, Page, Session, Tab};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{
    EventLoopProxy, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
    update_timers_and_animations,
};
use slint::{ComponentHandle, EventLoopError, LogicalPosition, Model, PhysicalSize, SharedString};

type Task = Box<dyn FnOnce() + Send>;

struct SoftwarePlatform {
    window: Rc<MinimalSoftwareWindow>,
    tasks: Sender<Task>,
}

struct Proxy(Sender<Task>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        Ok(())
    }

    fn invoke_from_event_loop(&self, event: Task) -> Result<(), EventLoopError> {
        self.0
            .send(event)
            .map_err(|_| EventLoopError::EventLoopTerminated)
    }
}

impl Platform for SoftwarePlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.tasks.clone())))
    }
}

fn pump_until(tasks: &Receiver<Task>, label: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !ready() {
        assert!(Instant::now() < deadline, "tempo esgotado: {label}");
        if let Ok(task) = tasks.recv_timeout(Duration::from_millis(15)) {
            task();
        }
        update_timers_and_animations();
    }
}

fn write_track(path: &Path, frequency: f32) {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for frame in 0..44_100 * 20 {
        let angle = std::f32::consts::TAU * frequency * frame as f32 / 44_100.0;
        writer.write_sample((angle.sin() * 1500.0) as i16).unwrap();
    }
    writer.finalize().unwrap();
}

#[test]
fn resizing_keeps_the_same_playing_track_queue_and_library_detail() {
    let (sender, tasks) = mpsc::channel();
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(SoftwarePlatform {
        window: window.clone(),
        tasks: sender,
    }))
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    std::fs::create_dir(&music).unwrap();
    write_track(&music.join("Primeira.wav"), 440.0);
    write_track(&music.join("Segunda.wav"), 523.0);
    std::fs::write(
        music.join("Primeira.lrc"),
        "[00:00.00]Primeiro verso
[00:07.00]Segundo verso
",
    )
    .unwrap();
    let app = App::build(&Options {
        data_dir: Some(dir.path().join("data")),
        config_path: Some(dir.path().join("config.toml")),
        extra_folders: vec![music],
        null_audio: true,
        software_renderer: true,
        no_remote: true,
        ..Options::default()
    })
    .unwrap();
    app.window.show().unwrap();
    let state = app.window.global::<AppState>();
    let session = app.window.global::<Session>();

    pump_until(&tasks, "indexação dos arquivos locais", || {
        state.get_has_library() && !state.get_loading() && !state.get_scanning()
    });
    session.invoke_go(Page::Library);
    state.invoke_open_collection("songs".into());
    pump_until(&tasks, "lista com duas faixas", || {
        state.get_detail_tracks().row_count() == 2
    });
    let first = state.get_detail_tracks().row_data(0).unwrap().id;
    let second = state.get_detail_tracks().row_data(1).unwrap().id;
    state.invoke_play_track(first.clone());
    pump_until(&tasks, "motor iniciou a primeira faixa", || {
        state.get_now().id == first && state.get_playing()
    });
    pump_until(&tasks, "carregamento da letra local", || {
        state.get_context_lyrics_state() == LyricsState::Ready && state.get_can_seek()
    });
    assert_eq!(
        state.get_context_lyrics().row_data(1).unwrap().as_str(),
        "Segundo verso"
    );
    state.invoke_seek_lyrics_time(state.get_context_lyric_times().row_data(1).unwrap());
    assert_eq!(state.get_context_verse(), 1);
    assert!((state.get_progress() - 0.35).abs() < 0.01);
    state.invoke_set_volume(0.31);
    state.set_search_text("busca anterior".into());
    state.set_settings_section(2);
    state.set_settings_query("volume".into());
    state.set_color_palette(4);
    state.invoke_palette_changed(4);
    state.set_player_open(true);
    state.set_queue_open(true);
    pump_until(&tasks, "motor tocando com uma faixa na fila", || {
        state.get_now().id == first
            && state.get_playing()
            && state.get_progress() > 0.0
            && state.get_queue().row_count() == 1
            && state.get_volume() == 0.31
    });

    let initial_progress = state.get_progress();
    let detail = state.get_detail_title();
    for width in [
        390, 780, 899, 900, 901, 1059, 1060, 1179, 1180, 1440, 1920, 900, 899, 390,
    ] {
        window.set_size(PhysicalSize::new(width, 650));
        update_timers_and_animations();
        let mut pixels = vec![PremultipliedRgbaColor::default(); width as usize * 650];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width as usize);
        });
        assert_eq!(
            app.window.get_desktop_expanded(),
            width >= 900,
            "largura {width}"
        );
        assert_eq!(state.get_now().id, first);
        assert!(state.get_playing());
        assert!(state.get_progress() >= initial_progress);
        assert_eq!(state.get_volume(), 0.31);
        assert_eq!(state.get_queue().row_data(0).unwrap().id, second);
        assert!(state.get_queue_open() && state.get_player_open());
        assert_eq!(state.get_tab(), Tab::Library);
        assert!(state.get_detail_open());
        assert_eq!(state.get_detail_title(), detail);
        assert_eq!(state.get_search_text().as_str(), "busca anterior");
        assert_eq!(state.get_settings_section(), 2);
        assert_eq!(state.get_settings_query().as_str(), "volume");
        assert_eq!(state.get_color_palette(), 4);
        assert_eq!(session.get_playback_track().id, first);
    }
    pump_until(
        &tasks,
        "avanço da reprodução após redimensionar",
        || {
            state.get_progress() > initial_progress
                && state.get_now().id == first
                && state.get_playing()
        },
    );

    state.set_mobile(true);
    window.set_size(PhysicalSize::new(1400, 844));
    assert!(!app.window.get_desktop_expanded());
    assert!(!session.get_live());
    assert_eq!(
        Rc::strong_count(&app.controller),
        2,
        "closures devem manter referências fracas"
    );
    app.controller.borrow_mut().set_library_layout(1, 2);
    app.finish();
    let saved = kazzu_app::config::Config::load(&dir.path().join("config.toml")).unwrap();
    assert_eq!((saved.library_view, saved.library_density), (1, 2));
    assert!((saved.volume - 0.31).abs() < 1e-6);
    assert_eq!(saved.color_palette, 4);

    desktop_shortcuts_record_dispatch_and_survive_restart(&window, &tasks);
}

fn key(window: &MinimalSoftwareWindow, text: impl Into<SharedString>) {
    let text = text.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}

fn ctrl_key(window: &MinimalSoftwareWindow, text: &str) {
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    key(window, text);
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
}

fn desktop_shortcuts_record_dispatch_and_survive_restart(
    window: &MinimalSoftwareWindow,
    tasks: &Receiver<Task>,
) {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let opts = Options {
        data_dir: Some(dir.path().join("data")),
        config_path: Some(config.clone()),
        null_audio: true,
        software_renderer: true,
        no_remote: true,
        ..Options::default()
    };
    let app = App::build(&opts).unwrap();
    app.window.show().unwrap();
    let state = app.window.global::<AppState>();
    let session = app.window.global::<Session>();
    session.invoke_go(Page::Settings);
    state.set_settings_section(4);
    window.set_size(PhysicalSize::new(1280, 820));
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    update_timers_and_animations();
    let mut pixels = vec![PremultipliedRgbaColor::default(); 1280 * 820];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1280);
    });

    let click_shuffle = || {
        let position = LogicalPosition::new(973., 408.);
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
        update_timers_and_animations();
    };
    let label = || state.get_desktop_shortcuts().row_data(4).unwrap().label;
    assert_eq!(label().as_str(), "S");

    click_shuffle();
    key(window, Key::Escape);
    assert_eq!(label().as_str(), "S");
    assert_eq!(session.get_page(), Page::Settings);
    click_shuffle();
    key(window, "j");
    assert_eq!(
        label().as_str(),
        "S",
        "um conflito preserva o atalho anterior"
    );
    ctrl_key(window, "u");
    assert_eq!(label().as_str(), "Ctrl + U");
    update_timers_and_animations();

    let was_shuffled = state.get_shuffle();
    key(window, "s");
    assert_eq!(state.get_shuffle(), was_shuffled);
    key(window, "u");
    assert_eq!(state.get_shuffle(), was_shuffled);
    ctrl_key(window, "u");
    pump_until(tasks, "atalho personalizado disparou o motor", || {
        state.get_shuffle() != was_shuffled
    });
    window.set_size(PhysicalSize::new(820, 650));
    update_timers_and_animations();
    ctrl_key(window, "u");
    pump_until(tasks, "atalho na janela compacta", || {
        state.get_shuffle() == was_shuffled
    });

    let error = state.invoke_record_shortcut(
        "back".into(),
        Key::Backspace.into(),
        false,
        false,
        false,
        false,
    );
    assert!(error.is_empty());
    assert_eq!(
        state
            .invoke_match_shortcut(Key::Escape.into(), false, false, false, false)
            .as_str(),
        ""
    );
    pump_until(tasks, "gravação durante a sessão", || {
        kazzu_app::config::Config::load(&config).is_ok_and(|cfg| {
            cfg.desktop_shortcuts
                .get("shuffle")
                .is_some_and(|key| key == "Ctrl+U")
                && cfg
                    .desktop_shortcuts
                    .get("back")
                    .is_some_and(String::is_empty)
        })
    });
    app.finish();

    let app = App::build(&opts).unwrap();
    let state = app.window.global::<AppState>();
    assert_eq!(
        state
            .get_desktop_shortcuts()
            .row_data(4)
            .unwrap()
            .label
            .as_str(),
        "Ctrl + U"
    );
    assert_eq!(
        state
            .get_desktop_shortcuts()
            .row_data(6)
            .unwrap()
            .label
            .as_str(),
        "Sem atalho"
    );
    assert!(state.invoke_reset_shortcut("shuffle".into()).is_empty());
    assert_eq!(
        state
            .get_desktop_shortcuts()
            .row_data(4)
            .unwrap()
            .label
            .as_str(),
        "S"
    );
    assert!(state.invoke_reset_shortcut("".into()).is_empty());
    assert_eq!(
        state
            .get_desktop_shortcuts()
            .row_data(6)
            .unwrap()
            .label
            .as_str(),
        "Esc"
    );
    pump_until(tasks, "restauração dos padrões gravada", || {
        kazzu_app::config::Config::load(&config).is_ok_and(|cfg| cfg.desktop_shortcuts.is_empty())
    });
    app.finish();
    assert!(
        !std::fs::read_to_string(config)
            .unwrap()
            .contains("[desktop_shortcuts]")
    );
}
