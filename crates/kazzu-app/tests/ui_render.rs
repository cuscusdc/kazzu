//! Teste de renderização das telas Slint, sem janela de verdade: plataforma de teste com o renderer de software.
//! Garante que todas as telas compilam, instanciam e desenham nos tamanhos desktop e mobile, nos dois temas, e grava
//! PNGs em `target/ui-snapshots/` para conferência visual (o blur só existe no FemtoVG: ver `--snapshot`).
//!
//! Um teste compartilha a única plataforma Slint instalada neste processo.

use std::path::PathBuf;
use std::rc::Rc;

use kazzu_app::art::{self, Pixels};
use kazzu_app::config::{AccentPref, StreamQualityPref, ThemePref};
use kazzu_app::slint_view::SlintView;
use kazzu_app::ui::{AppState, AppWindow, Page, Session, Tab, Theme};
use kazzu_app::view::View;
use kazzu_app::vm::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, PhysicalSize};
use std::cell::RefCell;

struct TestPlatform(Rc<MinimalSoftwareWindow>);

impl slint::platform::Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn cover(rgb: [u8; 3]) -> Pixels {
    let img = image::RgbaImage::from_fn(96, 96, |x, y| {
        let t = (x + y) as f32 / 190.0;
        image::Rgba([(f32::from(rgb[0]) * (1.0 - t * 0.4)) as u8, (f32::from(rgb[1]) * (1.0 - t * 0.4)) as u8, (f32::from(rgb[2]) * (1.0 - t * 0.4)) as u8, 255])
    });
    art::to_pixels(&img)
}

fn track(i: u32, title: &str, playing: bool) -> TrackVm {
    let even = i.is_multiple_of(2);
    TrackVm {
        id: i.to_string(),
        title: title.into(),
        artist: "Nina Sabiá".into(),
        album: "Calor de Março".into(),
        cover: Some(cover([220, 120 + i as u8 * 10, 80])),
        duration_label: "3:21".into(),
        codec: if even { "FLAC" } else { "MP3" }.into(),
        detail: if even { "24/96" } else { "320" }.into(),
        detail_long: if even { "24-bit/96 kHz" } else { "320 kbps" }.into(),
        hires: even,
        playing,
        ..Default::default()
    }
}

fn fill(view: &SlintView) {
    let tracks: Vec<TrackVm> = ["Quase Verão", "Calor de Março", "Sol de Quina", "Terra Firme", "Vento Sul"].iter().enumerate().map(|(i, t)| track(i as u32, t, i == 0)).collect();
    let albums: Vec<AlbumVm> = (0..6).map(|i| AlbumVm { id: i.to_string(), title: format!("Álbum {i}"), artist: "Aurora Vento".into(), cover: Some(cover([40 + i as u8 * 30, 120, 160])), cover_url: None }).collect();
    let hero = |i: u8, t: &str| HighlightVm { id: format!("yt:a{i}"), kind: "album".into(), caption: "Novo no YouTube Music".into(), title: t.into(), subtitle: "Nina Sabiá".into(), cover: Some(cover([230, 140 + i * 20, 90])), cover_url: None, tint: None };
    view.set_loading(false);
    view.set_home(&HomeVm {
        state: LoadStateVm::Ready,
        source_label: "Do YouTube Music".into(),
        banner: true,
        highlights: vec![hero(1, "Calor de Março"), hero(2, "Linha de Fuga")],
        quick_picks: tracks.iter().map(|t| TrackVm { why: "Em alta hoje".into(), source: "YouTube Music".into(), ..t.clone() }).collect(),
        mixes: vec![hero(3, "Mix Foco"), hero(4, "Mix Estrada")],
        albums: albums.clone(),
        recents: tracks.clone(),
        ..Default::default()
    });
    view.set_explore(&ExploreVm {
        state: LoadStateVm::Ready,
        new_releases: albums.clone(),
        moods: vec![HighlightVm { id: "mood:0".into(), kind: "mood".into(), title: "Foco".into(), tint: Some([40, 90, 120]), ..Default::default() }],
        trending: tracks.clone(),
        ..Default::default()
    });
    view.set_library(&LibraryVm {
        listening_summary: "42 min · 13 reproduções".into(),
        albums: albums.clone(),
        artists: vec![ArtistVm { id: "1".into(), name: "Nina Sabiá".into(), subtitle: "5 músicas".into(), ..Default::default() }],
        collections: vec![
            CollectionVm { id: "downloads".into(), title: "Baixados".into(), count_label: "Em breve".into(), covers: vec![], soon: true },
            CollectionVm { id: "liked".into(), title: "Curtidos".into(), count_label: "2 músicas".into(), covers: vec![], soon: false },
            CollectionVm { id: "albums".into(), title: "Álbuns".into(), count_label: "6 álbuns".into(), covers: vec![cover([30, 120, 140]), cover([200, 80, 70]), cover([230, 200, 90])], soon: false },
            CollectionVm { id: "playlists".into(), title: "Playlists".into(), count_label: "1 playlist".into(), covers: vec![cover([30, 120, 140]); 4], soon: false },
        ],
        playlists: vec![PlaylistVm { id: "1".into(), name: "Foco".into(), count_label: "5 músicas".into(), covers: vec![cover([30, 120, 140]), cover([200, 80, 70])] }],
    });
    view.set_settings(
        &SettingsVm { folders: vec!["/home/ana/Música".into()], summary: "1 pasta, 5 músicas".into(), has_library: true, track_count: 5 },
        &[ProviderVm { id: "ytmusic".into(), name: "YouTube Music".into(), status_label: "Ativo e padrão. Sem login.".into(), connected: true, available: true }],
    );
    view.set_queue(&QueueVm { tracks: tracks[1..].to_vec(), summary: "A seguir, 4 músicas, 13 min".into(), more_label: String::new(), note: "Quando a fila acabar, o Kazzu continua com músicas parecidas.".into() });
    view.set_search(&SearchVm { state: SearchStateVm::Results, songs: tracks.clone(), albums: albums.clone(), recent: vec!["aurora".into()], ..Default::default() });
    view.set_detail(&DetailVm {
        kind: DetailKindVm::Artist, state: LoadStateVm::Ready, title: "Nina Sabiá".into(), subtitle: "Artista do seu acervo".into(),
        description: "Uma artista que reúne canções de diferentes momentos. Informações fornecidas pelo catálogo, apresentadas com espaço para leitura.".into(),
        cover: Some(cover([120, 50, 80])), tracks: tracks.clone(), albums: albums.clone(),
        related: vec![hero(1, "Continue explorando")], ..Default::default()
    });
    let now = TrackVm { cover: Some(cover([230, 140, 90])), ..track(0, "Quase Verão", true) };
    view.set_playback(&PlaybackVm {
        has_now: true,
        now: Some(now),
        playing: true,
        volume: 0.8,
        output_name: "Fones do estúdio".into(),
        output_note: "Original, sem equalizador".into(),
        bit_perfect: true,
        origin: "Mix Foco".into(),
        source: "Do YouTube Music".into(),
        quality_label: "OPUS 160 kbps".into(),
        error_action: "Tentar de novo".into(),
        ..Default::default()
    });
    view.set_now_art(&NowArtVm { cover: Some(cover([230, 140, 90])), thumb: Some(cover([230, 140, 90])), backdrop: Some(cover([100, 50, 30])), ..Default::default() });
    view.set_progress(0.31, "1:02", "−2:19");
}

/// Desenha a janela e devolve RGBA 8 bits.
fn render(win: &MinimalSoftwareWindow, w: u32, h: u32) -> image::RgbaImage {
    win.set_size(PhysicalSize::new(w, h));
    let mut buf = vec![PremultipliedRgbaColor::default(); (w * h) as usize];
    // dois quadros: o primeiro aplica layout/animações iniciais; a pausa deixa terminar a entrada do player e das folhas
    // (esmaecer de 120 ms com Reduzir movimento), que usam o relógio de verdade
    for _ in 0..2 {
        std::thread::sleep(std::time::Duration::from_millis(140));
        slint::platform::update_timers_and_animations();
        win.draw_if_needed(|r| {
            r.render(&mut buf, w as usize);
        });
    }
    let mut img = image::RgbaImage::new(w, h);
    for (i, p) in buf.iter().enumerate() {
        img.put_pixel(i as u32 % w, i as u32 / w, image::Rgba([p.red, p.green, p.blue, 255]));
    }
    img
}

/// Quantidade de cores distintas numa região (aproximação de "tem conteúdo").
fn distinct(img: &image::RgbaImage, x: u32, y: u32, w: u32, h: u32) -> usize {
    let mut set = std::collections::HashSet::new();
    for yy in y..(y + h).min(img.height()) {
        for xx in x..(x + w).min(img.width()) {
            let p = img.get_pixel(xx, yy);
            set.insert([p[0] >> 2, p[1] >> 2, p[2] >> 2]);
        }
    }
    set.len()
}

fn out_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&dir).expect("criar target/ui-snapshots");
    dir
}

#[test]
fn renders_production_desktop_modes_and_settings_in_both_themes() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).expect("plataforma de teste");
    let ui = AppWindow::new().expect("AppWindow");
    ui.global::<Theme>().set_blur_supported(false);
    let view = SlintView::new(&ui);
    fill(&view);
    ui.show().expect("show");
    let state = ui.global::<AppState>();
    let session = ui.global::<Session>();
    state.set_adaptive_desktop(true);
    state.on_settings_match(|q, words| kazzu_app::app::settings_match(&q, &words));
    let dir = out_dir();

    session.invoke_go(Page::Home);
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    render(&window, 1440, 820);
    click(&window, 29.0, 155.0);
    slint::platform::update_timers_and_animations();
    assert_eq!(state.get_tab(), Tab::Library);
    click(&window, 29.0, 194.0);
    slint::platform::update_timers_and_animations();
    assert_eq!(state.get_tab(), Tab::Search);

    let queries: Rc<RefCell<Vec<String>>> = Rc::default();
    let recorded = queries.clone();
    state.on_search(move |query| recorded.borrow_mut().push(query.to_string()));
    state.set_search_text("".into());
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    click(&window, 195.0, 30.0);
    for text in ["a", "u", "r", "ó"] {
        window.dispatch_event(WindowEvent::KeyPressed { text: text.into() });
        window.dispatch_event(WindowEvent::KeyReleased { text: text.into() });
    }
    let enter: slint::SharedString = slint::platform::Key::Return.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: enter.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text: enter });
    assert_eq!(queries.borrow().last().map(String::as_str), Some("auró"));

    session.invoke_go(Page::Home);
    let home = render(&window, 1440, 820);
    let played = Rc::new(RefCell::new(Vec::new()));
    let capture = played.clone();
    state.on_play_track(move |track| capture.borrow_mut().push(track));
    click(&window, 126.0, 465.0);
    let first = state.get_quick_picks().row_data(0).expect("primeira escolha rápida").id;
    assert_eq!(*played.borrow(), [first.clone()]);
    click(&window, 209.0, 441.0);
    assert!(state.get_menu_open(), "menu da capa");
    assert_eq!(state.get_menu_track().id, first);
    assert_eq!(played.borrow().len(), 1, "o menu não dispara a reprodução");
    state.set_menu_open(false);
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(480.0, 460.0),
        delta_x: 0.0,
        delta_y: -360.0,
    });
    let scrolled = render(&window, 1440, 820);
    let top_content = |image: &image::RgbaImage| image::imageops::crop_imm(image, 80, 72, 300, 270).to_image();
    assert_ne!(top_content(&home), top_content(&scrolled), "rolagem com a roda");
    click(&window, 1414.0, 74.0);
    let returned = render(&window, 1440, 820);
    assert!(top_content(&home) == top_content(&returned), "retorno pelo trilho da rolagem");

    let screens = [
        ("home", Page::Home),
        ("explore", Page::Explore),
        ("library", Page::Library),
        ("search", Page::Search),
        ("settings", Page::Settings),
    ];
    for (theme, pref) in [("dark", ThemePref::Dark), ("light", ThemePref::Light)] {
        view.set_prefs(&PrefsVm {
            theme: pref,
            accent: AccentPref::Cover,
            reduce_motion: true,
            reduce_transparency: false,
            stream_quality: StreamQualityPref::Original,
            autoplay_radio: true,
        });
        for width in [390, 899, 900, 1180, 1440] {
            for (name, page) in screens {
                session.invoke_go(page);
                let image = render(&window, width, 820);
                assert_eq!(ui.get_desktop_expanded(), width >= 900);
                assert!(distinct(&image, 0, 0, width, 820) > 24, "{theme} {width} {name}");
                image.save(dir.join(format!("{theme}-{width}-{name}.png"))).unwrap();
            }
            session.invoke_go(Page::Library);
            state.set_detail_open(true);
            let item = render(&window, width, 820);
            state.set_detail_open(false);
            state.set_player_open(true);
            state.set_queue_open(true);
            let queue = render(&window, width, 820);
            assert_ne!(item, queue, "{theme} {width}: detalhe e fila coincidem");
            item.save(dir.join(format!("{theme}-{width}-detail.png"))).unwrap();
            queue.save(dir.join(format!("{theme}-{width}-queue.png"))).unwrap();
            assert!(ui.invoke_go_back() && state.get_player_open());
            assert!(ui.invoke_go_back() && !state.get_player_open());
        }
    }

    session.invoke_go(Page::Settings);
    state.set_settings_section(1);
    let appearance = render(&window, 1280, 820);
    state.set_settings_section(2);
    let playback = render(&window, 1280, 820);
    state.set_settings_query("volume".into());
    let filtered = render(&window, 1280, 820);
    assert_ne!(appearance, playback);
    assert_ne!(playback, filtered);
    filtered.save(dir.join("desktop-settings-filter.png")).unwrap();
    let volumes = Rc::new(RefCell::new(Vec::<f32>::new()));
    let captured = volumes.clone();
    state.on_set_volume(move |volume| captured.borrow_mut().push(volume));
    click(&window, 925.0, 228.0);
    let volume = *volumes.borrow().last().expect("controle de volume encontrado pela busca");
    assert!(volume > 0.3 && volume < 0.8);


}

/// Clique de verdade (mover, apertar, soltar) numa posição lógica da janela.
fn click(win: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    win.dispatch_event(WindowEvent::PointerMoved { position });
    win.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    win.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
}
