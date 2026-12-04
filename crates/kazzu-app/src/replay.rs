//! Replay uses the local listening history. No statistics leave the process.
use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Datelike, Local, NaiveDate, TimeZone, Timelike};
use kazzu_library::{Library, ReplayListen};

use crate::accent::Accent;
use crate::art::Pixels;
use crate::controller::Entry;

const MONTHS: [&str; 12] = [
    "Janeiro", "Fevereiro", "Março", "Abril", "Maio", "Junho", "Julho", "Agosto",
    "Setembro", "Outubro", "Novembro", "Dezembro",
];

#[derive(Clone, Default)]
pub struct ReplayRank {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub count: u64,
    pub listened_ms: u64,
    pub duration_ms: Option<u64>,
    pub album_id: Option<i64>,
    pub art: Option<Pixels>,
}

pub struct ReplaySummary {
    pub year: i32,
    pub period: String,
    pub total_ms: u64,
    pub plays: u64,
    pub distinct_songs: usize,
    pub distinct_artists: usize,
    pub distinct_albums: usize,
    pub active_days: usize,
    pub streak: u32,
    pub best_day: Option<(NaiveDate, u64)>,
    pub longest_session_ms: u64,
    pub favorite_hour: Option<usize>,
    pub hours: [u64; 24],
    pub release_year: Option<i32>,
    pub songs: Vec<ReplayRank>,
    pub artists: Vec<ReplayRank>,
    pub albums: Vec<ReplayRank>,
    pub entries: Vec<Entry>,
    pub accent: Accent,
}

pub fn bounds(year: i32, month: i32) -> Option<(i64, i64, String)> {
    let now = Local::now();
    if !(1970..=now.year()).contains(&year) || !(0..=12).contains(&month)
        || (year == now.year() && month > now.month() as i32)
    {
        return None;
    }
    let start = NaiveDate::from_ymd_opt(year, month.max(1) as u32, 1)?;
    let end = if month == 0 || month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)?
    } else {
        NaiveDate::from_ymd_opt(year, (month + 1) as u32, 1)?
    };
    // In zones with a midnight DST change, use the first valid instant of the day.
    let local_start = |day: NaiveDate| {
        (0..4).find_map(|hour| Local.from_local_datetime(&day.and_hms_opt(hour, 0, 0)?)
            .earliest().map(|time| time.timestamp()))
    };
    let period = if month == 0 { year.to_string() } else { format!("{} de {year}", MONTHS[(month - 1) as usize]) };
    Some((local_start(start)?, local_start(end)?.min(now.timestamp().saturating_add(1)), period))
}

fn rank(
    ranks: &mut HashMap<String, ReplayRank>, key: String, event: &ReplayListen,
    title: &str, subtitle: &str,
) {
    let r = ranks.entry(key.clone()).or_insert_with(|| ReplayRank {
        id: key, title: title.to_owned(), subtitle: subtitle.to_owned(),
        album_id: event.album_id, ..Default::default()
    });
    r.count += 1;
    r.listened_ms += event.listened_ms;
    r.album_id = r.album_id.or(event.album_id);
}

fn sorted(ranks: HashMap<String, ReplayRank>) -> Vec<ReplayRank> {
    let mut ranks: Vec<_> = ranks.into_values().collect();
    ranks.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| b.listened_ms.cmp(&a.listened_ms))
        .then_with(|| a.title.cmp(&b.title)).then_with(|| a.id.cmp(&b.id)));
    ranks.truncate(20);
    ranks
}

pub(crate) fn summarize(year: i32, period: String, listens: &[ReplayListen]) -> ReplaySummary {
    let mut songs = HashMap::new();
    let mut artists = HashMap::new();
    let mut albums = HashMap::new();
    let mut days = BTreeMap::<NaiveDate,u64>::new();
    let mut hours = [0u64; 24];
    let mut eligible_songs = HashSet::new();
    let mut year_total = 0i64;
    let mut year_count = 0usize;
    let mut session = 0u64;
    let mut longest = 0u64;
    let mut last_end: Option<i64> = None;

    for e in listens {
        rank(&mut songs, e.track_id.clone(), e, &e.title, &e.artist);
        if let Some(song) = songs.get_mut(&e.track_id) {
            song.duration_ms = song.duration_ms.or(e.duration_ms);
        }
        if !e.artist.is_empty() {
            rank(&mut artists, e.artist.to_lowercase(), e, &e.artist, "");
        }
        if !e.album.is_empty() {
            let key = format!("{}\0{}", e.album_artist.to_lowercase(), e.album.to_lowercase());
            rank(&mut albums, key, e, &e.album, &e.album_artist);
        }
        if let Some(day) = Local.timestamp_opt(e.ended_at, 0).single() {
            *days.entry(day.date_naive()).or_default() += e.listened_ms;
            hours[day.hour() as usize] += e.listened_ms;
        }
        let approximate_start = e.ended_at.saturating_sub((e.listened_ms / 1000) as i64);
        if last_end.is_some_and(|end| approximate_start.saturating_sub(end) > 30 * 60) {
            session = 0;
        }
        session += e.listened_ms;
        longest = longest.max(session);
        last_end = Some(e.ended_at);
        if let Some(released) = e.year.filter(|y| (1900..=year).contains(y)) {
            eligible_songs.insert(e.track_id.as_str());
            year_total += i64::from(released);
            year_count += 1;
        }
    }

    let mut streak = 0;
    let mut days_in_a_row = 0;
    let mut previous: Option<NaiveDate> = None;
    for day in days.keys().copied() {
        days_in_a_row = if previous.and_then(|p| p.succ_opt()) == Some(day) { days_in_a_row + 1 } else { 1 };
        streak = streak.max(days_in_a_row);
        previous = Some(day);
    }
    let favorite_hour = (0..24).max_by_key(|&hour| (hours[hour], 23 - hour)).filter(|&hour| hours[hour] > 0);
    let release_year = (eligible_songs.len() >= 5 && year_count >= listens.len().div_ceil(2))
        .then(|| ((year_total + year_count as i64 / 2) / year_count as i64) as i32);

    ReplaySummary {
        year, period, total_ms: listens.iter().map(|e| e.listened_ms).sum(), plays: listens.len() as u64,
        distinct_songs: songs.len(), distinct_artists: artists.len(), distinct_albums: albums.len(),
        active_days: days.len(), streak, best_day: days.into_iter().max_by_key(|&(day, ms)| (ms, std::cmp::Reverse(day))),
        longest_session_ms: longest, favorite_hour, hours, release_year,
        songs: sorted(songs), artists: sorted(artists), albums: sorted(albums),
        entries: Vec::new(), accent: Accent::BRAND,
    }
}

pub(crate) fn load(
    lib: &Library, year: i32, month: i32,
) -> Result<ReplaySummary, String> {
    let (from, until, period) = bounds(year, month).ok_or("Período inválido.")?;
    let listens = lib.replay_listens(from, until).map_err(|e| e.to_string())?;
    let mut summary = summarize(year, period, &listens);
    for song in &mut summary.songs {
        if let Some(id) = crate::ytm_vm::strip_remote(&song.id) {
            if let Some(track) = lib.replay_remote_track(id).map_err(|e| e.to_string())? {
                song.duration_ms = track.duration.map(|d| d.as_millis().min(u64::MAX as u128) as u64);
                summary.entries.push(Entry::Remote(Box::new(track)));
            }
        } else if song.id.parse::<i64>().is_ok() {
            summary.entries.push(Entry::Local(song.id.clone()));
        }
    }
    Ok(summary)
}

pub(crate) fn attach_art(summary: &mut ReplaySummary, mut cover: impl FnMut(i64) -> Option<Pixels>) {
    for rank in summary.songs.iter_mut().chain(&mut summary.artists).chain(&mut summary.albums) {
        rank.art = rank.album_id.and_then(&mut cover);
    }
    if let Some(image) = summary.songs.iter().find_map(|rank| rank.art.as_ref())
        && let Some(rgba) = image::RgbaImage::from_raw(image.width(), image.height(), image.as_bytes().to_vec())
    {
        summary.accent = crate::accent::derive(&rgba);
    }
}

pub(crate) fn present(window: &crate::ui::AppWindow, summary: Option<&ReplaySummary>, status: &str) {
    use slint::{ComponentHandle, Image, ModelRc};
    let state = window.global::<crate::ui::ReplayState>();
    state.set_status(status.into());
    state.set_loaded(summary.is_some());
    let Some(s) = summary else { return };
    let int = |value: u64| value.min(i32::MAX as u64) as i32;
    let duration = |ms| crate::format::duration_label_ms(ms);
    let rank = |items: &[ReplayRank]| ModelRc::from(items.iter().map(|r| crate::ui::ReplayRankRow {
        title: r.title.as_str().into(), subtitle: r.subtitle.as_str().into(),
        plays: int(r.count), duration: r.duration_ms.map(duration).unwrap_or_default().into(),
        cover: r.art.clone().map(Image::from_rgba8).unwrap_or_default(),
    }).collect::<Vec<_>>().as_slice());
    state.set_period(s.period.as_str().into());
    state.set_plays(int(s.plays));
    state.set_songs(int(s.distinct_songs as u64));
    state.set_artists(int(s.distinct_artists as u64));
    state.set_albums(int(s.distinct_albums as u64));
    state.set_active_days(int(s.active_days as u64));
    state.set_streak(int(s.streak as u64));
    let minutes = s.total_ms / 60_000;
    state.set_total(if minutes == 0 { "Menos de 1 minuto".into() } else { format!("{minutes} min").into() });
    state.set_hours(format!("{} h {:02} min", minutes / 60, minutes % 60).into());
    state.set_days(format!("{} d {} h", minutes / 1440, minutes / 60 % 24).into());
    state.set_session(duration(s.longest_session_ms).into());
    state.set_favorite_hour(s.favorite_hour.map_or(-1, |hour| hour as i32));
    let peak = s.hours.iter().copied().max().unwrap_or(0).max(1) as f32;
    let hourly = s.hours.map(|count| count as f32 / peak);
    state.set_hourly(ModelRc::from(hourly.as_slice()));
    if let Some((date, ms)) = s.best_day {
        state.set_best_date(date.format("%d/%m/%Y").to_string().into());
        state.set_best_day_total(duration(ms).into());
    } else {
        state.set_best_date("".into());
        state.set_best_day_total("".into());
    }
    state.set_age(s.release_year.map_or(-1, |yr| s.year - yr));
    state.set_release_year(s.release_year.unwrap_or(0));
    state.set_top_songs(rank(&s.songs));
    state.set_top_artists(rank(&s.artists));
    state.set_top_albums(rank(&s.albums));
    state.set_playable(!s.entries.is_empty());
    let [r, g, b] = s.accent.dark.accent;
    state.set_accent(slint::Color::from_rgb_u8(r, g, b));
}

pub(crate) fn wire<V: crate::view::View + 'static>(
    window: &crate::ui::AppWindow, controller: &std::rc::Rc<std::cell::RefCell<crate::controller::Controller<V>>>,
    data_dir: std::path::PathBuf,
) {
    use slint::ComponentHandle;
    let state = window.global::<crate::ui::ReplayState>();
    let today = Local::now();
    state.set_available(true);
    state.set_current_year(today.year());
    state.set_current_month(today.month() as i32);
    state.set_year(today.year());
    state.set_month(0);
    let weak = std::rc::Rc::downgrade(controller);
    state.on_load(move |year, month| {
        if let Some(c) = weak.upgrade() && let Ok(mut c) = c.try_borrow_mut() {
            c.load_replay(year, month);
        }
    });
    let weak = std::rc::Rc::downgrade(controller);
    state.on_play(move || {
        if let Some(c) = weak.upgrade() && let Ok(mut c) = c.try_borrow_mut() { c.play_replay(); }
    });
    let weak = std::rc::Rc::downgrade(controller);
    state.on_save_playlist(move || {
        if let Some(c) = weak.upgrade() && let Ok(mut c) = c.try_borrow_mut() { c.save_replay_playlist(); }
    });
    let weak = std::rc::Rc::downgrade(controller);
    state.on_mute(move |muted| {
        if let Some(c) = weak.upgrade() && let Ok(mut c) = c.try_borrow_mut() { c.set_replay_muted(muted); }
    });
    let was_fullscreen = std::cell::Cell::new(None);
    let weak = window.as_weak();
    state.on_set_fullscreen(move |enabled| {
        if let Some(w) = weak.upgrade() {
            if enabled {
                was_fullscreen.set(Some(w.window().is_fullscreen()));
                w.window().set_fullscreen(true);
            } else if let Some(previous) = was_fullscreen.take() {
                w.window().set_fullscreen(previous);
            }
        }
    });
    let weak = window.as_weak();
    state.on_export_image(move || {
        let Some(w) = weak.upgrade() else { return };
        let state = w.global::<crate::ui::ReplayState>();
        if !state.get_loaded() || state.get_exporting() { return }
        state.set_exporting(true);
        let dir = data_dir.join("Replay");
        let weak = weak.clone();
        slint::Timer::single_shot(std::time::Duration::from_millis(120), move || {
            let Some(w) = weak.upgrade() else { return };
            let state = w.global::<crate::ui::ReplayState>();
            if w.global::<crate::ui::Session>().get_replay_story() < 0 {
                state.set_exporting(false);
                return;
            }
            let file = dir.join(format!("Kazzu-Replay-{}-{}-{}.png", state.get_year(), state.get_month(),
                Local::now().format("%Y%m%d-%H%M%S-%3f")));
            let result = (|| -> Result<(), Box<dyn std::error::Error>> {
                let pixels = w.window().take_snapshot()?;
                let image = image::RgbaImage::from_raw(pixels.width(), pixels.height(), pixels.as_bytes().to_vec())
                    .ok_or("Imagem indisponível")?;
                std::fs::create_dir_all(&dir)?;
                image.save(&file)?;
                Ok(())
            })();
            state.set_exporting(false);
            state.set_export_status(match result {
                Ok(()) => format!("Imagem salva em {}", file.display()).into(),
                Err(error) => {
                    log::warn!("Falha na exportação do Replay: {error}");
                    "Não foi possível salvar a imagem neste renderizador.".into()
                }
            });
        });
    });
}
