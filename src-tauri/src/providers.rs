use crate::db::{AlbumItem, ArtistItem, Database, TrackInput, BLANK_COVER_URL};
use crate::ytdlp::{find_ytdlp, proxy_epoch, resolve_proxy};
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::watch;

const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
const YTM_CONTEXT: &str = r#"{"client":{"clientName":"WEB_REMIX","clientVersion":"1.20260115.01.00","hl":"en","gl":"US"}}"#;
const CATALOG_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000; // 7 days
const SEARCH_MEM_CACHE_TTL: Duration = Duration::from_secs(60);
const SEARCH_MEM_CACHE_MAX: usize = 64;

#[derive(Clone, Hash, PartialEq, Eq)]
struct ClientPoolKey {
    epoch: u64,
    proxy: Option<String>,
    timeout_secs: u64,
    direct: bool,
}

static HTTP_CLIENT_POOL: OnceLock<RwLock<HashMap<ClientPoolKey, Client>>> = OnceLock::new();
static SEARCH_MEM_CACHE: OnceLock<RwLock<HashMap<String, (Value, Instant)>>> = OnceLock::new();
static SEARCH_IN_FLIGHT: OnceLock<Mutex<HashMap<String, watch::Receiver<Option<Value>>>>> =
    OnceLock::new();
static LYRIC_IN_FLIGHT: OnceLock<Mutex<HashMap<String, watch::Receiver<Option<Value>>>>> =
    OnceLock::new();
static LYRIC_TRANSLATE_IN_FLIGHT: OnceLock<Mutex<HashMap<String, watch::Receiver<Option<Value>>>>> =
    OnceLock::new();

pub fn build_client(proxy_uri: Option<&str>) -> Client {
    build_client_with_timeout(proxy_uri, 15)
}

pub fn build_client_with_timeout(proxy_uri: Option<&str>, timeout_secs: u64) -> Client {
    let normalized_proxy = proxy_uri
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let epoch = proxy_epoch();
    let key = ClientPoolKey {
        epoch,
        proxy: normalized_proxy.clone(),
        timeout_secs,
        direct: false,
    };

    let pool = HTTP_CLIENT_POOL.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(guard) = pool.read() {
        if let Some(client) = guard.get(&key) {
            return client.clone();
        }
    }

    let mut builder = Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(timeout_secs))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(8)
        .tcp_keepalive(Duration::from_secs(30));
    if let Some(ref p) = normalized_proxy {
        if let Ok(proxy) = reqwest::Proxy::all(p) {
            builder = builder.proxy(proxy);
        }
    }
    let client = builder.build().unwrap_or_else(|_| Client::new());

    if let Ok(mut guard) = pool.write() {
        // Evict stale proxy epochs to keep pool bounded
        guard.retain(|k, _| k.direct || k.epoch == epoch);
        if guard.len() > 32 {
            guard.clear();
        }
        guard.insert(key, client.clone());
    }
    client
}

pub fn build_direct_client(timeout_secs: u64) -> Client {
    let key = ClientPoolKey {
        epoch: 0,
        proxy: None,
        timeout_secs,
        direct: true,
    };
    let pool = HTTP_CLIENT_POOL.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(guard) = pool.read() {
        if let Some(client) = guard.get(&key) {
            return client.clone();
        }
    }

    let client = Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(timeout_secs))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(8)
        .tcp_keepalive(Duration::from_secs(30))
        .no_proxy()
        .build()
        .unwrap_or_else(|_| Client::new());

    if let Ok(mut guard) = pool.write() {
        if guard.len() > 32 {
            let epoch = proxy_epoch();
            guard.retain(|k, _| k.direct || k.epoch == epoch);
        }
        guard.insert(key, client.clone());
    }
    client
}

fn attach_local_search_results(
    mut res: Value,
    local_songs: &[Value],
    local_albums: &[Value],
    local_artists: &[Value],
) -> Value {
    if let Some(obj) = res.pointer_mut("/result") {
        if let Some(map) = obj.as_object_mut() {
            map.insert("localSongs".into(), json!(local_songs));
            map.insert("localAlbums".into(), json!(local_albums));
            map.insert("localArtists".into(), json!(local_artists));
        }
    }
    res
}

fn put_search_mem_cache(mem_key: String, val: &Value) {
    let cache = SEARCH_MEM_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(mut guard) = cache.write() {
        if guard.len() >= SEARCH_MEM_CACHE_MAX {
            guard.retain(|_, (_, ts)| ts.elapsed() < SEARCH_MEM_CACHE_TTL);
            if guard.len() >= SEARCH_MEM_CACHE_MAX {
                guard.clear();
            }
        }
        guard.insert(mem_key, (val.clone(), Instant::now()));
    }
}

struct InFlightGuard {
    map: &'static OnceLock<Mutex<HashMap<String, watch::Receiver<Option<Value>>>>>,
    key: String,
    tx: Option<watch::Sender<Option<Value>>>,
}

impl InFlightGuard {
    fn finish(mut self, val: Value) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(val));
        }
        if let Some(m) = self.map.get() {
            if let Ok(mut g) = m.lock() {
                g.remove(&self.key);
            }
        }
    }
}

enum InFlightSlot {
    Leader(InFlightGuard),
    Follower(watch::Receiver<Option<Value>>),
}

fn acquire_inflight(
    map_lock: &'static OnceLock<Mutex<HashMap<String, watch::Receiver<Option<Value>>>>>,
    key: String,
) -> InFlightSlot {
    let map = map_lock.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(rx) = guard.get(&key) {
        InFlightSlot::Follower(rx.clone())
    } else {
        let (tx, rx) = watch::channel(None);
        guard.insert(key.clone(), rx);
        InFlightSlot::Leader(InFlightGuard {
            map: map_lock,
            key,
            tx: Some(tx),
        })
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Some(m) = self.map.get() {
            if let Ok(mut g) = m.lock() {
                g.remove(&self.key);
            }
        }
    }
}

/// Multi-source search router:
/// - `source == "youtube"`: direct YouTube search via YTM Innertube or `yt-dlp`
/// - `source == "bilibili"`: direct Bilibili search via public API
/// - `source == "catalog"` (default): Dual-engine Catalog (YouTube Music Innertube + iTunes fallback + Local files)
pub async fn search_all(
    db: &Database,
    keywords: &str,
    search_type: i64,
    limit: i64,
    offset: i64,
    source: &str,
) -> Value {
    let kw = keywords.trim();
    if kw.is_empty() {
        return json!({ "code": 200, "result": { "songs": [] } });
    }

    match source {
        "youtube" => {
            let songs = search_youtube_direct(db, kw, limit.clamp(5, 25) as usize).await;
            json!({
                "code": 200,
                "result": {
                    "songs": songs,
                    "songCount": songs.len()
                }
            })
        }
        "bilibili" => {
            let songs = search_bilibili_direct(db, kw, limit.clamp(5, 25) as usize).await;
            json!({
                "code": 200,
                "result": {
                    "songs": songs,
                    "songCount": songs.len()
                }
            })
        }
        _ => search_catalog(db, kw, search_type, limit, offset).await,
    }
}

/// Dual-engine catalog search (YouTube Music Innertube + iTunes fallback + Local files instant hit)
pub async fn search_catalog(
    db: &Database,
    keywords: &str,
    _search_type: i64,
    _limit: i64,
    _offset: i64,
) -> Value {
    let kw = keywords.trim();
    let (local_songs, local_albums, local_artists) = db.search_local(kw);

    let cache_key = format!("catalog:search:{}", kw.to_lowercase());
    let mem_key = format!("{}::{}", db.base_dir.to_string_lossy(), cache_key);

    // 0. Hot in-memory short-TTL cache (skips SQLite JSON deserialization)
    let mem_cache = SEARCH_MEM_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(guard) = mem_cache.read() {
        if let Some((cached, ts)) = guard.get(&mem_key) {
            if ts.elapsed() < SEARCH_MEM_CACHE_TTL {
                return attach_local_search_results(
                    cached.clone(),
                    &local_songs,
                    &local_albums,
                    &local_artists,
                );
            }
        }
    }

    if let Some(cached) = db.get_catalog_cache(&cache_key, CATALOG_CACHE_TTL_MS) {
        let has_songs = cached
            .pointer("/result/songs")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if has_songs {
            put_search_mem_cache(mem_key, &cached);
            return attach_local_search_results(
                cached,
                &local_songs,
                &local_albums,
                &local_artists,
            );
        }
    }

    // Singleflight deduplication for concurrent identical catalog searches
    match acquire_inflight(&SEARCH_IN_FLIGHT, mem_key.clone()) {
        InFlightSlot::Leader(inflight_guard) => {
            let proxy = resolve_proxy(None).await;
            let client = build_client(proxy.as_deref());

            // 1. Try YouTube Music Innertube search
            let remote_res = if let Some(ytm_res) = search_ytm_innertube(db, &client, kw).await {
                db.set_catalog_cache(&cache_key, &ytm_res);
                put_search_mem_cache(mem_key, &ytm_res);
                ytm_res
            } else {
                // 2. Fallback to Apple iTunes Search API
                let itunes_res = search_itunes_catalog(db, &client, kw).await;
                let itunes_has_songs = itunes_res
                    .pointer("/result/songs")
                    .and_then(|v| v.as_array())
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                if itunes_has_songs {
                    db.set_catalog_cache(&cache_key, &itunes_res);
                    put_search_mem_cache(mem_key, &itunes_res);
                }
                itunes_res
            };

            inflight_guard.finish(remote_res.clone());
            return attach_local_search_results(
                remote_res,
                &local_songs,
                &local_albums,
                &local_artists,
            );
        }
        InFlightSlot::Follower(mut rx) => {
            if rx.wait_for(|v| v.is_some()).await.is_ok() {
                if let Some(remote_res) = rx.borrow().clone() {
                    return attach_local_search_results(
                        remote_res,
                        &local_songs,
                        &local_albums,
                        &local_artists,
                    );
                }
            }
        }
    }

    // Fallback if leader task was dropped unexpectedly
    let proxy = resolve_proxy(None).await;
    let client = build_client(proxy.as_deref());
    let remote_res = if let Some(ytm_res) = search_ytm_innertube(db, &client, kw).await {
        db.set_catalog_cache(&cache_key, &ytm_res);
        put_search_mem_cache(mem_key, &ytm_res);
        ytm_res
    } else {
        let itunes_res = search_itunes_catalog(db, &client, kw).await;
        let itunes_has_songs = itunes_res
            .pointer("/result/songs")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if itunes_has_songs {
            db.set_catalog_cache(&cache_key, &itunes_res);
            put_search_mem_cache(mem_key, &itunes_res);
        }
        itunes_res
    };
    attach_local_search_results(remote_res, &local_songs, &local_albums, &local_artists)
}

const YTM_PARAMS_SONGS: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA==";
const YTM_PARAMS_ALBUMS: &str = "EgWKAQIYAWoKEAkQBRAKEAMQBA==";

async fn ytm_post_search(client: &Client, kw: &str, params: Option<&str>) -> Option<Value> {
    let url = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
    let mut body = json!({
        "context": serde_json::from_str::<Value>(YTM_CONTEXT).unwrap_or(Value::Null),
        "query": kw
    });
    if let Some(p) = params {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("params".into(), json!(p));
        }
    }
    let resp = client
        .post(url)
        .header("Origin", "https://music.youtube.com")
        .header("Referer", "https://music.youtube.com/")
        .json(&body)
        .send()
        .await
        .ok()?;
    resp.json::<Value>().await.ok()
}

fn find_first_ytm_video_id(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(vid) = map.get("videoId").and_then(|x| x.as_str()) {
                let trimmed = vid.trim();
                if trimmed.len() == 11
                    && trimmed
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    return Some(trimmed.to_string());
                }
            }
            for child in map.values() {
                if let Some(found) = find_first_ytm_video_id(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(found) = find_first_ytm_video_id(item) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

/// Lightweight YTM Innertube song lookup returning the first matching 11-char YouTube `videoId`.
/// Used by C3 `stream_resolver` to fast-path legacy `ncm` / `itunes` tracks without `yt-dlp ytsearch1:`.
pub(crate) async fn search_ytm_first_video_id(client: &Client, query: &str) -> Option<String> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let payload = ytm_post_search(client, q, Some(YTM_PARAMS_SONGS)).await?;
    find_first_ytm_video_id(&payload)
}

fn upgrade_ytm_thumb(url: &str) -> String {
    if let Some(idx) = url.find("=w") {
        let suffix = &url[idx..];
        if suffix.contains("-h") {
            return format!("{}=w544-h544-l90-rj", &url[..idx]);
        }
    }
    url.to_string()
}

fn extract_four_digit_year(text: &str) -> String {
    for token in text.split(|c: char| !c.is_ascii_digit()) {
        if token.len() == 4 && (token.starts_with("19") || token.starts_with("20")) {
            return token.to_string();
        }
    }
    String::new()
}

fn parse_ytm_song_item(
    db: &Database,
    r: &Value,
    fallback_artist: Option<(&str, &str)>,
    fallback_pic: &str,
) -> Option<Value> {
    let flex = r.get("flexColumns").and_then(|v| v.as_array());
    let col0_runs = flex
        .and_then(|f| f.first())
        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs"))
        .and_then(|v| v.as_array());
    let col1_runs = flex
        .and_then(|f| f.get(1))
        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs"))
        .and_then(|v| v.as_array());
    let col2_runs = flex
        .and_then(|f| f.get(2))
        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs"))
        .and_then(|v| v.as_array());

    let title = col0_runs
        .and_then(|runs| runs.first())
        .and_then(|x| x.get("text"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }

    let video_id = r
        .pointer("/playlistItemData/videoId")
        .or_else(|| {
            col0_runs
                .and_then(|arr| arr.first())
                .and_then(|x| x.pointer("/navigationEndpoint/watchEndpoint/videoId"))
        })
        .and_then(|v| v.as_str())?;

    let thumb = r
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .map(upgrade_ytm_thumb)
        .unwrap_or_else(|| fallback_pic.to_string());

    // Extract real artist(s) with UC... browseId when available
    let mut artists: Vec<ArtistItem> = Vec::new();
    let mut album_id_opt: Option<String> = None;
    let mut album_name_opt: Option<String> = None;
    let mut colon_dur_opt: Option<i64> = None;

    for runs_opt in [col1_runs, col2_runs] {
        if let Some(runs) = runs_opt {
            for run in runs {
                let txt = run
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if txt.is_empty() || txt == "•" || txt == "·" || txt == "&" || txt == "," {
                    continue;
                }
                if let Some(bid) = run
                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                    .and_then(|v| v.as_str())
                {
                    if bid.starts_with("UC") {
                        let aid = format!("ytm:{}", bid);
                        if !artists.iter().any(|a| a.name == txt) {
                            artists.push(ArtistItem {
                                id: json!(aid),
                                name: txt.to_string(),
                            });
                        }
                    } else if bid.starts_with("MPREb_") || bid.starts_with("OLAK") {
                        album_id_opt = Some(format!("ytm:{}", bid));
                        album_name_opt = Some(txt.to_string());
                    }
                } else if txt.contains(':')
                    && txt.chars().all(|c| c.is_ascii_digit() || c == ':')
                {
                    colon_dur_opt = Some(parse_colon_duration_ms(txt));
                }
            }
        }
    }

    if artists.is_empty() {
        if let Some((fb_id, fb_name)) = fallback_artist {
            artists.push(ArtistItem {
                id: json!(fb_id),
                name: fb_name.to_string(),
            });
        } else {
            let fallback_name = col1_runs
                .and_then(|runs| {
                    runs.iter()
                        .filter_map(|r| r.get("text").and_then(|v| v.as_str()))
                        .map(|s| s.trim())
                        .find(|s| {
                            !s.is_empty()
                                && *s != "Song"
                                && *s != "Video"
                                && *s != "•"
                                && !s.contains(':')
                        })
                })
                .unwrap_or("Unknown Artist");
            artists.push(ArtistItem {
                id: json!(format!("local:artist:{}", fallback_name)),
                name: fallback_name.to_string(),
            });
        }
    }

    let dt = r
        .pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text/runs/0/text")
        .and_then(|v| v.as_str())
        .map(parse_colon_duration_ms)
        .or(colon_dur_opt)
        .unwrap_or(210_000);

    let album_item = AlbumItem {
        id: json!(album_id_opt.unwrap_or_else(|| "ytm:album".to_string())),
        name: album_name_opt.unwrap_or_else(|| title.clone()),
        pic_url: thumb,
    };

    let track_input = TrackInput {
        id: format!("yt:{}", video_id),
        name: title,
        dt,
        artists,
        album: Some(album_item),
        source_url: Some(format!("https://music.youtube.com/watch?v={}", video_id)),
        source_type: Some("yt".into()),
        track_no: None,
        disc_no: None,
        audio_path: None,
        storage_tier: None,
        file_size: None,
    };

    let num_id = db.upsert_track(&track_input).ok()?;
    db.get_track_json(num_id)
}

async fn search_ytm_innertube(db: &Database, client: &Client, kw: &str) -> Option<Value> {
    let (general_opt, albums_opt, songs_opt) = tokio::join!(
        ytm_post_search(client, kw, None),
        ytm_post_search(client, kw, Some(YTM_PARAMS_ALBUMS)),
        ytm_post_search(client, kw, Some(YTM_PARAMS_SONGS)),
    );

    let mut artists: Vec<Value> = Vec::new();
    let mut albums: Vec<Value> = Vec::new();
    let mut songs: Vec<Value> = Vec::new();

    // 1. Parse general search for Top Artist / Top Album & Artist items
    if let Some(ref data) = general_opt {
        if let Some(section_list) = data
            .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
            .and_then(|v| v.as_array())
        {
            for sec in section_list {
                if let Some(card) = sec.get("musicCardShelfRenderer") {
                    let card_title = card
                        .pointer("/title/runs/0/text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let browse_id = card
                        .pointer("/title/runs/0/navigationEndpoint/browseEndpoint/browseId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let thumb = card
                        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
                        .and_then(|v| v.as_array())
                        .and_then(|arr| arr.last())
                        .and_then(|t| t.get("url"))
                        .and_then(|u| u.as_str())
                        .map(upgrade_ytm_thumb)
                        .unwrap_or_else(|| BLANK_COVER_URL.to_string());

                    if browse_id.starts_with("UC") && !card_title.is_empty() {
                        artists.push(json!({
                            "id": format!("ytm:{}", browse_id),
                            "name": card_title,
                            "picUrl": thumb,
                            "img1v1Url": thumb,
                            "musicSize": 0,
                            "albumSize": 0,
                            "subText": "Artist"
                        }));
                    } else if (browse_id.starts_with("MPREb_") || browse_id.starts_with("OLAK"))
                        && !card_title.is_empty()
                    {
                        let sub_runs = card.pointer("/subtitle/runs").and_then(|v| v.as_array());
                        let mut ar_name = "Unknown Artist";
                        let mut ar_id = "ytm:unknown".to_string();
                        if let Some(runs) = sub_runs {
                            for run in runs {
                                if let Some(bid) = run
                                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                                    .and_then(|v| v.as_str())
                                {
                                    if bid.starts_with("UC") {
                                        ar_id = format!("ytm:{}", bid);
                                        ar_name = run
                                            .get("text")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("Unknown Artist");
                                        break;
                                    }
                                }
                            }
                        }
                        albums.push(json!({
                            "id": format!("ytm:{}", browse_id),
                            "name": card_title,
                            "picUrl": thumb,
                            "type": "Album",
                            "releaseYear": "",
                            "publishTime": 0,
                            "size": 0,
                            "artist": { "id": ar_id, "name": ar_name },
                            "artists": [{ "id": ar_id, "name": ar_name }]
                        }));
                    }
                }

                let items = sec
                    .pointer("/itemSectionRenderer/contents")
                    .or_else(|| sec.pointer("/musicShelfRenderer/contents"))
                    .and_then(|v| v.as_array());
                if let Some(item_arr) = items {
                    for item in item_arr {
                        let Some(r) = item.get("musicResponsiveListItemRenderer") else {
                            continue;
                        };
                        let bid = r
                            .pointer("/navigationEndpoint/browseEndpoint/browseId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if bid.starts_with("UC") {
                            let title = r
                                .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let thumb = r
                                .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
                                .and_then(|v| v.as_array())
                                .and_then(|arr| arr.last())
                                .and_then(|t| t.get("url"))
                                .and_then(|u| u.as_str())
                                .map(upgrade_ytm_thumb)
                                .unwrap_or_else(|| BLANK_COVER_URL.to_string());
                            let full_id = format!("ytm:{}", bid);
                            if !title.is_empty()
                                && !artists
                                    .iter()
                                    .any(|a| a.get("id").and_then(|v| v.as_str()) == Some(&full_id))
                            {
                                artists.push(json!({
                                    "id": full_id,
                                    "name": title,
                                    "picUrl": thumb,
                                    "img1v1Url": thumb,
                                    "musicSize": 0,
                                    "albumSize": 0,
                                    "subText": "Artist"
                                }));
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Parse filtered Albums response (clean official albums with artist UC... & year)
    for src_opt in [&albums_opt, &general_opt] {
        let Some(ref data) = src_opt else { continue };
        let Some(section_list) = data
            .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        for sec in section_list {
            let Some(item_arr) = sec.pointer("/musicShelfRenderer/contents").and_then(|v| v.as_array()) else {
                continue;
            };
            for item in item_arr {
                let Some(r) = item.get("musicResponsiveListItemRenderer") else {
                    continue;
                };
                let bid = r
                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !(bid.starts_with("MPREb_") || bid.starts_with("OLAK")) {
                    continue;
                }
                let full_id = format!("ytm:{}", bid);
                if albums
                    .iter()
                    .any(|al| al.get("id").and_then(|v| v.as_str()) == Some(&full_id))
                {
                    continue;
                }
                let title = r
                    .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Album");
                let col1_runs = r
                    .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")
                    .and_then(|v| v.as_array());
                let sub_text = col1_runs
                    .map(|runs| {
                        runs.iter()
                            .filter_map(|x| x.get("text").and_then(|v| v.as_str()))
                            .collect::<Vec<_>>()
                            .join("")
                    })
                    .unwrap_or_default();
                let year = extract_four_digit_year(&sub_text);
                let mut ar_name = "Unknown Artist".to_string();
                let mut ar_id = String::new();
                if let Some(runs) = col1_runs {
                    for run in runs {
                        if let Some(abid) = run
                            .pointer("/navigationEndpoint/browseEndpoint/browseId")
                            .and_then(|v| v.as_str())
                        {
                            if abid.starts_with("UC") {
                                ar_id = format!("ytm:{}", abid);
                                ar_name = run
                                    .get("text")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Unknown Artist")
                                    .to_string();
                                break;
                            }
                        }
                    }
                }
                if ar_id.is_empty() {
                    ar_id = format!("local:artist:{}", ar_name);
                }
                let thumb = r
                    .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.last())
                    .and_then(|t| t.get("url"))
                    .and_then(|u| u.as_str())
                    .map(upgrade_ytm_thumb)
                    .unwrap_or_else(|| BLANK_COVER_URL.to_string());

                albums.push(json!({
                    "id": full_id,
                    "name": title,
                    "picUrl": thumb,
                    "type": if sub_text.contains("Single") || sub_text.contains("EP") { "Single" } else { "Album" },
                    "releaseYear": year,
                    "publishTime": 0,
                    "size": 0,
                    "artist": { "id": ar_id, "name": ar_name },
                    "artists": [{ "id": ar_id, "name": ar_name }]
                }));
            }
        }
    }

    // 3. Parse filtered Official Songs response (100% Art Tracks, square covers, zero MVs)
    let song_source = songs_opt.as_ref().or(general_opt.as_ref());
    if let Some(data) = song_source {
        if let Some(section_list) = data
            .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
            .and_then(|v| v.as_array())
        {
            for sec in section_list {
                let Some(item_arr) = sec.pointer("/musicShelfRenderer/contents").and_then(|v| v.as_array()) else {
                    continue;
                };
                for item in item_arr {
                    let Some(r) = item.get("musicResponsiveListItemRenderer") else {
                        continue;
                    };
                    if let Some(track_json) = parse_ytm_song_item(db, r, None, BLANK_COVER_URL) {
                        let tid = track_json.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                        if tid > 0
                            && !songs
                                .iter()
                                .any(|s| s.get("id").and_then(|v| v.as_i64()) == Some(tid))
                        {
                            songs.push(track_json);
                        }
                    }
                }
            }
        }
    }

    if artists.is_empty() && albums.is_empty() && songs.is_empty() {
        return None;
    }

    Some(json!({
        "code": 200,
        "provider": "ytm",
        "result": {
            "artists": artists,
            "albums": albums,
            "songs": songs,
            "songCount": songs.len()
        }
    }))
}

async fn search_itunes_catalog(db: &Database, client: &Client, kw: &str) -> Value {
    let kw_encoded = urlencoding::encode(kw);

    let artist_url = format!(
        "https://itunes.apple.com/search?term={}&media=music&entity=musicArtist&limit=6",
        kw_encoded
    );
    let album_url = format!(
        "https://itunes.apple.com/search?term={}&media=music&entity=album&limit=12",
        kw_encoded
    );
    let song_url = format!(
        "https://itunes.apple.com/search?term={}&media=music&entity=song&limit=20",
        kw_encoded
    );

    let (r_artist, r_album, r_song) = tokio::join!(
        client.get(&artist_url).send(),
        client.get(&album_url).send(),
        client.get(&song_url).send(),
    );

    let mut artists = Vec::new();
    if let Ok(resp) = r_artist {
        if let Ok(data) = resp.json::<Value>().await {
            if let Some(arr) = data.get("results").and_then(|v| v.as_array()) {
                for item in arr {
                    let aid = item.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let aname = item.get("artistName").and_then(|v| v.as_str()).unwrap_or("");
                    if aid > 0 && !aname.is_empty() {
                        artists.push(json!({
                            "id": format!("itunes:{}", aid),
                            "name": aname,
                            "picUrl": BLANK_COVER_URL,
                            "img1v1Url": BLANK_COVER_URL,
                            "musicSize": 0,
                            "albumSize": 0,
                            "subText": "Artist"
                        }));
                    }
                }
            }
        }
    }

    let mut albums = Vec::new();
    if let Ok(resp) = r_album {
        if let Ok(data) = resp.json::<Value>().await {
            if let Some(arr) = data.get("results").and_then(|v| v.as_array()) {
                for item in arr {
                    let cid = item.get("collectionId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let cname = item.get("collectionName").and_then(|v| v.as_str()).unwrap_or("");
                    let aname = item.get("artistName").and_then(|v| v.as_str()).unwrap_or("");
                    let aid = item.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let cover = item.get("artworkUrl100")
                        .and_then(|v| v.as_str())
                        .map(|u| u.replace("100x100bb", "512x512bb"))
                        .unwrap_or_else(|| BLANK_COVER_URL.to_string());
                    let year = item.get("releaseDate")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.split('-').next())
                        .unwrap_or("");

                    if cid > 0 && !cname.is_empty() {
                        albums.push(json!({
                            "id": format!("itunes:{}", cid),
                            "name": cname,
                            "picUrl": cover,
                            "type": "Album",
                            "releaseYear": year,
                            "publishTime": 0,
                            "size": item.get("trackCount").and_then(|v| v.as_i64()).unwrap_or(0),
                            "artist": { "id": format!("itunes:{}", aid), "name": aname },
                            "artists": [{ "id": format!("itunes:{}", aid), "name": aname }]
                        }));
                    }
                }
            }
        }
    }

    let mut songs = Vec::new();
    if let Ok(resp) = r_song {
        if let Ok(data) = resp.json::<Value>().await {
            if let Some(arr) = data.get("results").and_then(|v| v.as_array()) {
                for item in arr {
                    let tid = item.get("trackId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let tname = item.get("trackName").and_then(|v| v.as_str()).unwrap_or("");
                    let aname = item.get("artistName").and_then(|v| v.as_str()).unwrap_or("Unknown");
                    let aid = item.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let alname = item.get("collectionName").and_then(|v| v.as_str()).unwrap_or("Single");
                    let cid = item.get("collectionId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let cover = item.get("artworkUrl100")
                        .and_then(|v| v.as_str())
                        .map(|u| u.replace("100x100bb", "512x512bb"))
                        .unwrap_or_else(|| BLANK_COVER_URL.to_string());
                    let dt = item.get("trackTimeMillis").and_then(|v| v.as_i64()).unwrap_or(210_000);
                    let track_no = item.get("trackNumber").and_then(|v| v.as_i64()).unwrap_or(1);
                    let disc_no = item.get("discNumber").and_then(|v| v.as_i64()).unwrap_or(1).to_string();

                    if tid > 0 && !tname.is_empty() {
                        let track_input = TrackInput {
                            id: format!("itunes:{}", tid),
                            name: tname.to_string(),
                            dt,
                            artists: vec![ArtistItem {
                                id: json!(format!("itunes:{}", aid)),
                                name: aname.to_string(),
                            }],
                            album: Some(AlbumItem {
                                id: json!(format!("itunes:{}", cid)),
                                name: alname.to_string(),
                                pic_url: cover,
                            }),
                            source_url: None,
                            source_type: Some("itunes".into()),
                            track_no: Some(track_no),
                            disc_no: Some(disc_no),
                            audio_path: None,
                            storage_tier: None,
                            file_size: None,
                        };
                        if let Ok(num_id) = db.upsert_track(&track_input) {
                            if let Some(t) = db.get_track_json(num_id) {
                                songs.push(t);
                            }
                        }
                    }
                }
            }
        }
    }

    json!({
        "code": 200,
        "provider": "itunes",
        "result": {
            "artists": artists,
            "albums": albums,
            "songs": songs,
            "songCount": songs.len()
        }
    })
}

// ----------------------------------------------------------------------------
// Artist Details (`/artists`)
// ----------------------------------------------------------------------------

pub async fn get_artist_detail(db: &Database, id_str: &str) -> Value {
    let trimmed = id_str.trim();

    // 1. Local artist
    if trimmed.starts_with("local:artist:") {
        let name = &trimmed["local:artist:".len()..];
        let (local_songs, local_albums) = db.get_local_artist_songs_and_albums(name);
        return json!({
            "code": 200,
            "artist": {
                "id": trimmed,
                "name": name,
                "picUrl": local_albums.first().and_then(|a| a.get("picUrl")).and_then(|v| v.as_str()).unwrap_or(BLANK_COVER_URL),
                "genre": "",
                "musicSize": local_songs.len(),
                "albumSize": local_albums.len(),
                "localCount": local_songs.len()
            },
            "localSongs": local_songs,
            "hotSongs": local_songs,
            "hotAlbums": local_albums
        });
    }

    // 2. iTunes artist
    if trimmed.starts_with("itunes:") {
        let itunes_id = &trimmed["itunes:".len()..];
        let cache_key = format!("catalog:artist:itunes:{}", itunes_id);
        if let Some(mut cached) = db.get_catalog_cache(&cache_key, CATALOG_CACHE_TTL_MS) {
            refresh_artist_local_songs(db, &mut cached);
            return cached;
        }
        let res = fetch_itunes_artist(db, itunes_id).await;
        if res.pointer("/hotSongs/0").is_some() || res.pointer("/hotAlbums/0").is_some() {
            db.set_catalog_cache(&cache_key, &res);
        }
        return res;
    }

    // 3. YouTube Music artist
    let browse_id = if trimmed.starts_with("ytm:") {
        &trimmed["ytm:".len()..]
    } else {
        trimmed
    };

    let cache_key = format!("catalog:artist:{}", browse_id);
    if let Some(mut cached) = db.get_catalog_cache(&cache_key, CATALOG_CACHE_TTL_MS) {
        refresh_artist_local_songs(db, &mut cached);
        return cached;
    }

    let proxy = resolve_proxy(None).await;
    let client = build_client(proxy.as_deref());

    if let Some(ytm_data) = fetch_ytm_artist_browse(db, &client, browse_id).await {
        db.set_catalog_cache(&cache_key, &ytm_data);
        return ytm_data;
    }

    // Fallback empty
    json!({
        "code": 200,
        "artist": {
            "id": format!("ytm:{}", browse_id),
            "name": "Artist",
            "picUrl": BLANK_COVER_URL,
            "genre": "",
            "musicSize": 0,
            "albumSize": 0,
            "localCount": 0
        },
        "localSongs": [],
        "hotSongs": [],
        "hotAlbums": []
    })
}

fn refresh_artist_local_songs(db: &Database, payload: &mut Value) {
    let artist_name = payload
        .pointer("/artist/name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if artist_name.is_empty() {
        return;
    }
    let (local_songs, _) = db.get_local_artist_songs_and_albums(&artist_name);
    let local_count = local_songs.len();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("localSongs".into(), json!(local_songs));
    }
    if let Some(ar_obj) = payload.get_mut("artist").and_then(|v| v.as_object_mut()) {
        ar_obj.insert("localCount".into(), json!(local_count));
    }
}

async fn fetch_ytm_artist_browse(db: &Database, client: &Client, browse_id: &str) -> Option<Value> {
    let url = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
    let body = json!({
        "context": serde_json::from_str::<Value>(YTM_CONTEXT).unwrap_or(Value::Null),
        "browseId": browse_id
    });

    let resp = client
        .post(url)
        .header("Origin", "https://music.youtube.com")
        .header("Referer", "https://music.youtube.com/")
        .json(&body)
        .send()
        .await
        .ok()?;

    let data = resp.json::<Value>().await.ok()?;

    let header = data.get("header")?;
    let h_type = header.as_object()?.keys().next()?;
    let h_obj = header.get(h_type)?;

    let artist_name = h_obj
        .pointer("/title/runs/0/text")
        .and_then(|v| v.as_str())
        .unwrap_or("Artist")
        .to_string();

    let thumbs = h_obj
        .pointer("/foregroundThumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .or_else(|| h_obj.pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails"))
        .and_then(|v| v.as_array());

    let pic_url = thumbs
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .unwrap_or(BLANK_COVER_URL)
        .to_string();

    let contents = data
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(|v| v.as_array())?;

    let mut hot_songs = Vec::new();
    let mut hot_albums = Vec::new();
    let full_artist_id = format!("ytm:{}", browse_id);

    for sec in contents {
        if let Some(shelf) = sec.get("musicShelfRenderer") {
            if let Some(track_items) = shelf.get("contents").and_then(|v| v.as_array()) {
                for item in track_items {
                    let Some(r) = item.get("musicResponsiveListItemRenderer") else {
                        continue;
                    };
                    if let Some(t) = parse_ytm_song_item(
                        db,
                        r,
                        Some((&full_artist_id, &artist_name)),
                        &pic_url,
                    ) {
                        hot_songs.push(t);
                    }
                }
            }
        } else if let Some(carousel) = sec.get("musicCarouselShelfRenderer") {
            let h_title = carousel
                .pointer("/header/musicCarouselShelfBasicHeaderRenderer/title/runs/0/text")
                .and_then(|v| v.as_str())
                .unwrap_or("");

            if h_title.contains("Album") || h_title.contains("Single") || h_title.contains("EP") {
                let is_single = h_title.contains("Single") || h_title.contains("EP");
                if let Some(items) = carousel.get("contents").and_then(|v| v.as_array()) {
                    for it in items {
                        let renderer = it.as_object()?.values().next()?;
                        let title = renderer
                            .pointer("/title/runs/0/text")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Untitled")
                            .to_string();
                        let sub_runs = renderer.pointer("/subtitle/runs").and_then(|v| v.as_array());
                        let sub_text = sub_runs
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|r| r.get("text").and_then(|v| v.as_str()))
                                    .collect::<Vec<_>>()
                                    .join("")
                            })
                            .unwrap_or_default();
                        let year: String = sub_text
                            .chars()
                            .filter(|c| c.is_ascii_digit())
                            .collect::<Vec<_>>()
                            .chunks(4)
                            .next()
                            .map(|chk| chk.iter().collect())
                            .unwrap_or_default();

                        let item_browse_id = renderer
                            .pointer("/navigationEndpoint/browseEndpoint/browseId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");

                        let item_thumb = renderer
                            .pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails")
                            .and_then(|v| v.as_array())
                            .and_then(|arr| arr.last())
                            .and_then(|t| t.get("url"))
                            .and_then(|u| u.as_str())
                            .map(|u| u.replace("=w226-h226", "=w544-h544"))
                            .unwrap_or_else(|| BLANK_COVER_URL.to_string());

                        hot_albums.push(json!({
                            "id": format!("ytm:{}", item_browse_id),
                            "name": title,
                            "picUrl": item_thumb,
                            "type": if is_single { "Single" } else { "Album" },
                            "releaseYear": year,
                            "publishTime": 0,
                            "size": 0,
                            "artist": { "id": format!("ytm:{}", browse_id), "name": &artist_name },
                            "artists": [{ "id": format!("ytm:{}", browse_id), "name": &artist_name }]
                        }));
                    }
                }
            }
        }
    }

    // Supplement inline 5 songs up to 20 official tracks so "SHOW ALL" works on Artist Index
    if hot_songs.len() < 15 && !artist_name.is_empty() {
        if let Some(extra_data) = ytm_post_search(client, &artist_name, Some(YTM_PARAMS_SONGS)).await {
            if let Some(sec_list) = extra_data
                .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
                .and_then(|v| v.as_array())
            {
                let target_lower = artist_name.to_lowercase();
                for sec in sec_list {
                    let Some(item_arr) = sec.pointer("/musicShelfRenderer/contents").and_then(|v| v.as_array()) else {
                        continue;
                    };
                    for item in item_arr {
                        if hot_songs.len() >= 20 {
                            break;
                        }
                        let Some(r) = item.get("musicResponsiveListItemRenderer") else {
                            continue;
                        };
                        if let Some(t) = parse_ytm_song_item(
                            db,
                            r,
                            Some((&full_artist_id, &artist_name)),
                            &pic_url,
                        ) {
                            let tid = t.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                            let matches_artist = t
                                .get("ar")
                                .and_then(|v| v.as_array())
                                .map(|arr| {
                                    arr.iter().any(|a| {
                                        a.get("id").and_then(|v| v.as_str()) == Some(&full_artist_id)
                                            || a.get("name")
                                                .and_then(|v| v.as_str())
                                                .map(|n| n.to_lowercase() == target_lower)
                                                .unwrap_or(false)
                                    })
                                })
                                .unwrap_or(false);
                            if tid > 0
                                && matches_artist
                                && !hot_songs
                                    .iter()
                                    .any(|s| s.get("id").and_then(|v| v.as_i64()) == Some(tid))
                            {
                                hot_songs.push(t);
                            }
                        }
                    }
                }
            }
        }
    }

    let (local_songs, _) = db.get_local_artist_songs_and_albums(&artist_name);

    Some(json!({
        "code": 200,
        "artist": {
            "id": format!("ytm:{}", browse_id),
            "name": artist_name,
            "picUrl": pic_url,
            "genre": "",
            "musicSize": hot_songs.len(),
            "albumSize": hot_albums.len(),
            "localCount": local_songs.len()
        },
        "localSongs": local_songs,
        "hotSongs": hot_songs,
        "hotAlbums": hot_albums
    }))
}

async fn fetch_itunes_artist(db: &Database, itunes_id: &str) -> Value {
    let proxy = resolve_proxy(None).await;
    let client = build_client(proxy.as_deref());
    let songs_url = format!(
        "https://itunes.apple.com/lookup?id={}&entity=song&limit=25",
        itunes_id
    );
    let albums_url = format!(
        "https://itunes.apple.com/lookup?id={}&entity=album&limit=50",
        itunes_id
    );

    let (r_songs, r_albums) = tokio::join!(
        client.get(&songs_url).send(),
        client.get(&albums_url).send(),
    );

    let mut artist_name = "Unknown Artist".to_string();
    let mut hot_songs = Vec::new();
    let mut hot_albums = Vec::new();

    if let Ok(resp) = r_songs {
        if let Ok(data) = resp.json::<Value>().await {
            if let Some(arr) = data.get("results").and_then(|v| v.as_array()) {
                for (idx, item) in arr.iter().enumerate() {
                    if idx == 0 {
                        if let Some(name) = item.get("artistName").and_then(|v| v.as_str()) {
                            artist_name = name.to_string();
                        }
                        continue;
                    }
                    let tid = item.get("trackId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let tname = item.get("trackName").and_then(|v| v.as_str()).unwrap_or("");
                    let alname = item.get("collectionName").and_then(|v| v.as_str()).unwrap_or("Single");
                    let cid = item.get("collectionId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let cover = item.get("artworkUrl100")
                        .and_then(|v| v.as_str())
                        .map(|u| u.replace("100x100bb", "512x512bb"))
                        .unwrap_or_else(|| BLANK_COVER_URL.to_string());
                    let dt = item.get("trackTimeMillis").and_then(|v| v.as_i64()).unwrap_or(210_000);

                    if tid > 0 && !tname.is_empty() {
                        let track_input = TrackInput {
                            id: format!("itunes:{}", tid),
                            name: tname.to_string(),
                            dt,
                            artists: vec![ArtistItem {
                                id: json!(format!("itunes:{}", itunes_id)),
                                name: artist_name.clone(),
                            }],
                            album: Some(AlbumItem {
                                id: json!(format!("itunes:{}", cid)),
                                name: alname.to_string(),
                                pic_url: cover,
                            }),
                            source_url: None,
                            source_type: Some("itunes".into()),
                            track_no: None,
                            disc_no: None,
                            audio_path: None,
                            storage_tier: None,
                            file_size: None,
                        };
                        if let Ok(num_id) = db.upsert_track(&track_input) {
                            if let Some(t) = db.get_track_json(num_id) {
                                hot_songs.push(t);
                            }
                        }
                    }
                }
            }
        }
    }

    if let Ok(resp) = r_albums {
        if let Ok(data) = resp.json::<Value>().await {
            if let Some(arr) = data.get("results").and_then(|v| v.as_array()) {
                for (idx, item) in arr.iter().enumerate() {
                    if idx == 0 {
                        continue;
                    }
                    let cid = item.get("collectionId").and_then(|v| v.as_i64()).unwrap_or(0);
                    let cname = item.get("collectionName").and_then(|v| v.as_str()).unwrap_or("");
                    let cover = item.get("artworkUrl100")
                        .and_then(|v| v.as_str())
                        .map(|u| u.replace("100x100bb", "512x512bb"))
                        .unwrap_or_else(|| BLANK_COVER_URL.to_string());
                    let year = item.get("releaseDate")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.split('-').next())
                        .unwrap_or("");

                    if cid > 0 && !cname.is_empty() {
                        hot_albums.push(json!({
                            "id": format!("itunes:{}", cid),
                            "name": cname,
                            "picUrl": cover,
                            "type": "Album",
                            "releaseYear": year,
                            "publishTime": 0,
                            "size": item.get("trackCount").and_then(|v| v.as_i64()).unwrap_or(0),
                            "artist": { "id": format!("itunes:{}", itunes_id), "name": &artist_name },
                            "artists": [{ "id": format!("itunes:{}", itunes_id), "name": &artist_name }]
                        }));
                    }
                }
            }
        }
    }

    let (local_songs, _) = db.get_local_artist_songs_and_albums(&artist_name);

    json!({
        "code": 200,
        "artist": {
            "id": format!("itunes:{}", itunes_id),
            "name": artist_name,
            "picUrl": hot_albums.first().and_then(|a| a.get("picUrl")).and_then(|v| v.as_str()).unwrap_or(BLANK_COVER_URL),
            "genre": "",
            "musicSize": hot_songs.len(),
            "albumSize": hot_albums.len(),
            "localCount": local_songs.len()
        },
        "localSongs": local_songs,
        "hotSongs": hot_songs,
        "hotAlbums": hot_albums
    })
}

// ----------------------------------------------------------------------------
// Album Details (`/album`)
// ----------------------------------------------------------------------------

pub async fn get_album_detail(db: &Database, id_str: &str) -> Value {
    let trimmed = id_str.trim();

    // 1. Local album
    if trimmed.starts_with("local:album:") {
        let rest = &trimmed["local:album:".len()..];
        let (album_name, artist_name) = match rest.rsplit_once("::") {
            Some((al, ar)) => (al, Some(ar)),
            None => (rest, None),
        };

        if let Some((album_meta, songs)) = db.get_local_album_detail(album_name, artist_name) {
            return json!({
                "code": 200,
                "album": album_meta,
                "songs": songs
            });
        }
        return json!({ "code": 404, "album": null, "songs": [] });
    }

    // 2. iTunes album
    if trimmed.starts_with("itunes:") {
        let cid = &trimmed["itunes:".len()..];
        let cache_key = format!("catalog:album:itunes:{}", cid);
        if let Some(cached) = db.get_catalog_cache(&cache_key, CATALOG_CACHE_TTL_MS) {
            return cached;
        }
        let res = fetch_itunes_album(db, cid).await;
        if res.get("code").and_then(|v| v.as_i64()) == Some(200) {
            db.set_catalog_cache(&cache_key, &res);
        }
        return res;
    }

    // 3. YouTube Music album
    let browse_id = if trimmed.starts_with("ytm:") {
        &trimmed["ytm:".len()..]
    } else {
        trimmed
    };

    let cache_key = format!("catalog:album:{}", browse_id);
    if let Some(cached) = db.get_catalog_cache(&cache_key, CATALOG_CACHE_TTL_MS) {
        return cached;
    }

    let proxy = resolve_proxy(None).await;
    let client = build_client(proxy.as_deref());

    if let Some(ytm_data) = fetch_ytm_album_browse(db, &client, browse_id).await {
        db.set_catalog_cache(&cache_key, &ytm_data);
        return ytm_data;
    }

    json!({ "code": 404, "album": null, "songs": [] })
}

async fn fetch_ytm_album_browse(db: &Database, client: &Client, browse_id: &str) -> Option<Value> {
    let url = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
    let body = json!({
        "context": serde_json::from_str::<Value>(YTM_CONTEXT).unwrap_or(Value::Null),
        "browseId": browse_id
    });

    let resp = client
        .post(url)
        .header("Origin", "https://music.youtube.com")
        .header("Referer", "https://music.youtube.com/")
        .json(&body)
        .send()
        .await
        .ok()?;

    let data = resp.json::<Value>().await.ok()?;
    let two_col = data.pointer("/contents/twoColumnBrowseResultsRenderer")?;

    // Header extraction
    let header = two_col.pointer("/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicResponsiveHeaderRenderer")?;

    let album_title = header
        .pointer("/title/runs/0/text")
        .and_then(|v| v.as_str())
        .unwrap_or("Album")
        .to_string();

    let artist_name = header
        .pointer("/straplineTextOne/runs/0/text")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Artist")
        .to_string();

    let artist_id = header
        .pointer("/straplineTextOne/runs/0/navigationEndpoint/browseEndpoint/browseId")
        .and_then(|v| v.as_str())
        .map(|s| format!("ytm:{}", s))
        .unwrap_or_else(|| format!("local:artist:{}", artist_name));

    let thumbs = header
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(|v| v.as_array());

    let cover_url = thumbs
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .map(|u| u.replace("=w226-h226", "=w544-h544"))
        .unwrap_or_else(|| BLANK_COVER_URL.to_string());

    let sub_text = header
        .pointer("/subtitle/runs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|r| r.get("text").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();

    let year: String = sub_text
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .chunks(4)
        .next()
        .map(|chk| chk.iter().collect())
        .unwrap_or_default();

    // Track list extraction
    let tracks_arr = two_col.pointer("/secondaryContents/sectionListRenderer/contents/0/musicShelfRenderer/contents")
        .and_then(|v| v.as_array())?;

    let mut songs = Vec::with_capacity(tracks_arr.len());

    for (i, it) in tracks_arr.iter().enumerate() {
        let r = match it.get("musicResponsiveListItemRenderer") {
            Some(val) => val,
            None => continue,
        };

        let t_name = r
            .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
            .and_then(|v| v.as_str())
            .unwrap_or("Track")
            .to_string();

        let dur_str = r
            .pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text/runs/0/text")
            .and_then(|v| v.as_str())
            .unwrap_or("3:30");

        let dt = parse_colon_duration_ms(dur_str);
        let vid = r.pointer("/playlistItemData/videoId").and_then(|v| v.as_str());

        if let Some(video_id) = vid {
            let track_input = TrackInput {
                id: format!("yt:{}", video_id),
                name: t_name,
                dt,
                artists: vec![ArtistItem {
                    id: json!(&artist_id),
                    name: artist_name.clone(),
                }],
                album: Some(AlbumItem {
                    id: json!(format!("ytm:{}", browse_id)),
                    name: album_title.clone(),
                    pic_url: cover_url.clone(),
                }),
                source_url: Some(format!("https://music.youtube.com/watch?v={}", video_id)),
                source_type: Some("yt".into()),
                track_no: Some((i + 1) as i64),
                disc_no: Some("1".into()),
                audio_path: None,
                storage_tier: None,
                file_size: None,
            };
            if let Ok(num_id) = db.upsert_track(&track_input) {
                if let Some(t) = db.get_track_json(num_id) {
                    songs.push(t);
                }
            }
        }
    }

    Some(json!({
        "code": 200,
        "album": {
            "id": format!("ytm:{}", browse_id),
            "name": album_title,
            "picUrl": cover_url,
            "type": if sub_text.contains("Single") { "Single" } else { "Album" },
            "releaseYear": year,
            "publishTime": 0,
            "size": songs.len(),
            "artist": { "id": artist_id, "name": &artist_name },
            "artists": [{ "id": artist_id, "name": &artist_name }]
        },
        "songs": songs
    }))
}

async fn fetch_itunes_album(db: &Database, cid: &str) -> Value {
    let proxy = resolve_proxy(None).await;
    let client = build_client(proxy.as_deref());
    let url = format!(
        "https://itunes.apple.com/lookup?id={}&entity=song&limit=200",
        cid
    );

    let Ok(resp) = client.get(&url).send().await else {
        return json!({ "code": 404, "album": null, "songs": [] });
    };
    let Ok(data) = resp.json::<Value>().await else {
        return json!({ "code": 404, "album": null, "songs": [] });
    };

    let Some(results) = data.get("results").and_then(|v| v.as_array()) else {
        return json!({ "code": 404, "album": null, "songs": [] });
    };

    if results.is_empty() {
        return json!({ "code": 404, "album": null, "songs": [] });
    }

    let col_header = &results[0];
    let album_name = col_header.get("collectionName").and_then(|v| v.as_str()).unwrap_or("Album");
    let artist_name = col_header.get("artistName").and_then(|v| v.as_str()).unwrap_or("Unknown Artist");
    let artist_id = col_header.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0);
    let cover = col_header.get("artworkUrl100")
        .and_then(|v| v.as_str())
        .map(|u| u.replace("100x100bb", "512x512bb"))
        .unwrap_or_else(|| BLANK_COVER_URL.to_string());
    let year = col_header.get("releaseDate")
        .and_then(|v| v.as_str())
        .and_then(|s| s.split('-').next())
        .unwrap_or("");

    let mut songs = Vec::new();
    for item in results.iter().skip(1) {
        let tid = item.get("trackId").and_then(|v| v.as_i64()).unwrap_or(0);
        let tname = item.get("trackName").and_then(|v| v.as_str()).unwrap_or("");
        let dt = item.get("trackTimeMillis").and_then(|v| v.as_i64()).unwrap_or(210_000);
        let t_no = item.get("trackNumber").and_then(|v| v.as_i64()).unwrap_or(1);
        let d_no = item.get("discNumber").and_then(|v| v.as_i64()).unwrap_or(1).to_string();

        if tid > 0 && !tname.is_empty() {
            let track_input = TrackInput {
                id: format!("itunes:{}", tid),
                name: tname.to_string(),
                dt,
                artists: vec![ArtistItem {
                    id: json!(format!("itunes:{}", artist_id)),
                    name: artist_name.to_string(),
                }],
                album: Some(AlbumItem {
                    id: json!(format!("itunes:{}", cid)),
                    name: album_name.to_string(),
                    pic_url: cover.clone(),
                }),
                source_url: None,
                source_type: Some("itunes".into()),
                track_no: Some(t_no),
                disc_no: Some(d_no),
                audio_path: None,
                storage_tier: None,
                file_size: None,
            };
            if let Ok(num_id) = db.upsert_track(&track_input) {
                if let Some(t) = db.get_track_json(num_id) {
                    songs.push(t);
                }
            }
        }
    }

    json!({
        "code": 200,
        "album": {
            "id": format!("itunes:{}", cid),
            "name": album_name,
            "picUrl": cover,
            "type": "Album",
            "releaseYear": year,
            "publishTime": 0,
            "size": songs.len(),
            "artist": { "id": format!("itunes:{}", artist_id), "name": artist_name },
            "artists": [{ "id": format!("itunes:{}", artist_id), "name": artist_name }]
        },
        "songs": songs
    })
}

// ----------------------------------------------------------------------------
// Synced Lyrics Cascade (LRCLIB -> QQ Public -> Kugou Public) & Cache Upgrade
// ----------------------------------------------------------------------------

const LYRIC_CHECKED_SENTINEL: &str = "__oto_checked__";
const LYRIC_RETRY_TTL_MS: i64 = 24 * 60 * 60 * 1000; // 24 hours

fn now_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn sanitize_tlyric_out(tlyric: &str) -> &str {
    if tlyric == LYRIC_CHECKED_SENTINEL {
        ""
    } else {
        tlyric
    }
}

pub async fn fetch_lyrics(db: &Database, num_id: i64) -> Value {
    let cached = db.get_cached_lyrics_entry(num_id);
    let track_meta = match db.get_track_json(num_id) {
        Some(m) => m,
        None => {
            if let Some((lrc, tlyric, _)) = cached {
                if !lrc.trim().is_empty() {
                    return format_lyric_response(&lrc, sanitize_tlyric_out(&tlyric));
                }
            }
            return format_lyric_response("", "");
        }
    };

    let is_local_track = track_meta
        .get("storageTier")
        .and_then(|v| v.as_str())
        .map(|s| s == "local")
        .unwrap_or(false)
        || track_meta
            .get("sourceType")
            .and_then(|v| v.as_str())
            .map(|s| s == "local")
            .unwrap_or(false);

    let mut plain_fallback: Option<(String, String)> = None;

    if let Some((cached_lrc, cached_tlyric, updated_at)) = cached {
        let clean_tlyric = sanitize_tlyric_out(&cached_tlyric).to_string();
        let recently_checked = cached_tlyric == LYRIC_CHECKED_SENTINEL
            && (now_epoch_ms().saturating_sub(updated_at) < LYRIC_RETRY_TTL_MS);

        // Local tracks: always trust user's embedded tag or sidecar .lrc verbatim (even 1-line notes)
        if is_local_track && !cached_lrc.trim().is_empty() {
            return format_lyric_response(&cached_lrc, &clean_tlyric);
        }

        if !cached_lrc.is_empty() {
            if has_synced_timestamps(&cached_lrc) && is_meaningful_lyrics(&cached_lrc) {
                return format_lyric_response(&cached_lrc, &clean_tlyric);
            }
            if is_meaningful_lyrics(&cached_lrc) {
                if recently_checked {
                    return format_lyric_response(&cached_lrc, &clean_tlyric);
                }
                plain_fallback = Some((cached_lrc, clean_tlyric));
            }
        } else if recently_checked {
            // Negative cache hit (instrumental / no lyrics found across all 3 providers within 24h)
            return format_lyric_response("", "");
        }
    }

    let raw_title = track_meta.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let raw_artist = track_meta
        .pointer("/ar/0/name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let raw_album = track_meta
        .pointer("/al/name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let track_no = track_meta
        .get("trackNo")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let duration_ms = track_meta.get("dt").and_then(|v| v.as_i64()).unwrap_or(0);

    let clean_title = clean_lyric_title(raw_title);
    let core_title = strip_feat_and_brackets(&clean_title);
    let clean_artist = clean_lyric_artist(raw_artist);

    if clean_title.is_empty() {
        return format_lyric_response("", "");
    }

    let mut search_titles = vec![clean_title.clone()];
    if !core_title.is_empty() && core_title != clean_title {
        search_titles.push(core_title.clone());
    }

    let lyric_sf_key = format!("{}::lyric:{}", db.base_dir.to_string_lossy(), num_id);
    match acquire_inflight(&LYRIC_IN_FLIGHT, lyric_sf_key) {
        InFlightSlot::Leader(inflight_guard) => {
            let result = fetch_lyrics_uncached(
                db,
                num_id,
                raw_title,
                raw_album,
                track_no,
                duration_ms,
                &clean_title,
                &core_title,
                &clean_artist,
                &search_titles,
                plain_fallback,
            )
            .await;
            inflight_guard.finish(result.clone());
            return result;
        }
        InFlightSlot::Follower(mut rx) => {
            if rx.wait_for(|v| v.is_some()).await.is_ok() {
                if let Some(res) = rx.borrow().clone() {
                    return res;
                }
            }
        }
    }

    fetch_lyrics_uncached(
        db,
        num_id,
        raw_title,
        raw_album,
        track_no,
        duration_ms,
        &clean_title,
        &core_title,
        &clean_artist,
        &search_titles,
        plain_fallback,
    )
    .await
}

async fn fetch_lyrics_uncached(
    db: &Database,
    num_id: i64,
    raw_title: &str,
    raw_album: &str,
    track_no: i64,
    duration_ms: i64,
    clean_title: &str,
    core_title: &str,
    clean_artist: &str,
    search_titles: &[String],
    mut plain_fallback: Option<(String, String)>,
) -> Value {
    let direct_client = build_direct_client(5);
    let proxy_uri = resolve_proxy(None).await;
    let proxy_client = proxy_uri
        .as_deref()
        .map(|p| build_client_with_timeout(Some(p), 5));

    // 1-3. Run LRCLIB, QQ Music, and Kugou concurrently, preserving strict priority order (LRCLIB -> QQ -> Kugou)
    let lrclib_fut = async {
        let mut lrc_plain: Option<(String, String)> = None;
        for q_title in search_titles {
            let (synced_opt, plain_opt, net_ok) = fetch_lrclib_candidates(
                &direct_client,
                proxy_client.as_ref(),
                q_title,
                clean_title,
                core_title,
                clean_artist,
                duration_ms,
            )
            .await;
            if let Some(synced) = synced_opt {
                return (Some((synced, String::new())), lrc_plain);
            }
            if lrc_plain.is_none() {
                if let Some(plain) = plain_opt {
                    lrc_plain = Some((plain, String::new()));
                }
            }
            if !net_ok {
                break;
            }
        }
        (None, lrc_plain)
    };

    let qq_fut = async {
        let mut qq_plain: Option<(String, String)> = None;
        for q_title in search_titles {
            if let Some((lrc, tlyric)) = fetch_qq_synced_lyrics(
                &direct_client,
                proxy_client.as_ref(),
                q_title,
                clean_title,
                core_title,
                clean_artist,
                duration_ms,
                &mut qq_plain,
            )
            .await
            {
                return (Some((lrc, tlyric)), qq_plain);
            }
        }
        (None, qq_plain)
    };

    let kugou_fut = async {
        let mut kg_plain: Option<(String, String)> = None;
        for q_title in search_titles {
            if let Some(lrc) = fetch_kugou_synced_lyrics(
                &direct_client,
                proxy_client.as_ref(),
                q_title,
                clean_title,
                core_title,
                clean_artist,
                duration_ms,
                &mut kg_plain,
            )
            .await
            {
                return (Some((lrc, String::new())), kg_plain);
            }
        }
        (None, kg_plain)
    };

    let ((lrc_synced, lrc_plain), (qq_synced, qq_plain), (kg_synced, kg_plain)) =
        tokio::join!(lrclib_fut, qq_fut, kugou_fut);

    if let Some((lrc, tlyric)) = lrc_synced.or(qq_synced).or(kg_synced) {
        db.save_lyrics(num_id, &lrc, &tlyric);
        return format_lyric_response(&lrc, &tlyric);
    }

    if plain_fallback.is_none() {
        plain_fallback = lrc_plain.or(qq_plain).or(kg_plain);
    }

    // 3.5 Cross-language resolution for overseas English-localized Chinese releases
    //     (e.g. YouTube Music "Trap Jacky Cheung (feat. KIV)" -> "陷阱张学友 (feat. KIV)")
    if !contains_cjk(clean_title) && !clean_artist.is_empty() {
        // Layer A: Apple iTunes global trackId -> CN storefront localized CJK title lookup
        if let Some(cjk_title) = resolve_cjk_title_via_itunes(
            &direct_client,
            proxy_client.as_ref(),
            clean_title,
            core_title,
            clean_artist,
            duration_ms,
        )
        .await
        {
            let cjk_core = strip_feat_and_brackets(&cjk_title);
            let mut cjk_queries = vec![cjk_title.clone()];
            if !cjk_core.is_empty() && cjk_core != cjk_title {
                cjk_queries.push(cjk_core.clone());
            }

            let qq_cjk_fut = async {
                let mut fb: Option<(String, String)> = None;
                for q_title in &cjk_queries {
                    if let Some((lrc, tlyric)) = fetch_qq_synced_lyrics(
                        &direct_client,
                        proxy_client.as_ref(),
                        q_title,
                        &cjk_title,
                        &cjk_core,
                        clean_artist,
                        duration_ms,
                        &mut fb,
                    )
                    .await
                    {
                        return (Some((lrc, tlyric)), fb);
                    }
                }
                (None, fb)
            };

            let kg_cjk_fut = async {
                let mut fb: Option<(String, String)> = None;
                for q_title in &cjk_queries {
                    if let Some(lrc) = fetch_kugou_synced_lyrics(
                        &direct_client,
                        proxy_client.as_ref(),
                        q_title,
                        &cjk_title,
                        &cjk_core,
                        clean_artist,
                        duration_ms,
                        &mut fb,
                    )
                    .await
                    {
                        return (Some((lrc, String::new())), fb);
                    }
                }
                (None, fb)
            };

            let ((qq_res, qq_fb), (kg_res, kg_fb)) = tokio::join!(qq_cjk_fut, kg_cjk_fut);
            if let Some((lrc, tlyric)) = qq_res.or(kg_res) {
                db.save_lyrics(num_id, &lrc, &tlyric);
                return format_lyric_response(&lrc, &tlyric);
            }
            if plain_fallback.is_none() {
                plain_fallback = qq_fb.or(kg_fb);
            }
        }

        // Layer B: Same-album + artist + feat + track_no / unique-duration fingerprint on QQ
        //          (handles Explicit CN-delisted album tracks like PSY.P "ULTRA")
        if let Some((lrc, tlyric)) = fetch_qq_album_fingerprint_lyrics(
            &direct_client,
            proxy_client.as_ref(),
            raw_title,
            clean_title,
            clean_artist,
            raw_album,
            duration_ms,
            track_no,
            &mut plain_fallback,
        )
        .await
        {
            db.save_lyrics(num_id, &lrc, &tlyric);
            return format_lyric_response(&lrc, &tlyric);
        }
    }

    // 4. Fallback to valid multi-line plain lyrics if no synced LRC exists anywhere
    if let Some((plain_lrc, plain_tlyric)) = plain_fallback {
        let marker_tlyric = if plain_tlyric.is_empty() {
            LYRIC_CHECKED_SENTINEL
        } else {
            plain_tlyric.as_str()
        };
        db.save_lyrics(num_id, &plain_lrc, marker_tlyric);
        return format_lyric_response(&plain_lrc, &plain_tlyric);
    }

    // Record 24h negative cache so instrumental/unlisted tracks don't re-query all 3 sources on every play.
    // Never overwrite a local track's non-empty lyrics (already returned above).
    db.save_lyrics(num_id, "", LYRIC_CHECKED_SENTINEL);

    format_lyric_response("", "")
}

fn strip_zero_width(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            !matches!(
                c,
                '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
            )
        })
        .collect()
}

fn clean_lyric_title(raw: &str) -> String {
    let mut s = strip_zero_width(raw).trim().to_string();
    let noise_tags = [
        "(Official Music Video)",
        "(Official Video)",
        "(Official Audio)",
        "(Official Lyric Video)",
        "(Lyric Video)",
        "(Lyrics)",
        "(Audio)",
        "(Explicit)",
        "[Explicit]",
        "（Explicit）",
    ];
    for tag in noise_tags {
        // Use to_ascii_lowercase() so UTF-8 byte lengths are strictly 1:1 with `s` (safe for İ/ẞ/etc.)
        let tag_lower = tag.to_ascii_lowercase();
        while let Some(idx) = s.to_ascii_lowercase().find(&tag_lower) {
            s.replace_range(idx..idx + tag.len(), " ");
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_feat_and_brackets(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut depth_round = 0i32;
    let mut depth_square = 0i32;
    let mut depth_cjk = 0i32;

    for ch in title.chars() {
        match ch {
            '(' | '（' => depth_round += 1,
            ')' | '）' => {
                if depth_round > 0 {
                    depth_round -= 1;
                }
            }
            '[' => depth_square += 1,
            ']' => {
                if depth_square > 0 {
                    depth_square -= 1;
                }
            }
            '【' => depth_cjk += 1,
            '】' => {
                if depth_cjk > 0 {
                    depth_cjk -= 1;
                }
            }
            _ => {
                if depth_round == 0 && depth_square == 0 && depth_cjk == 0 {
                    out.push(ch);
                }
            }
        }
    }

    let cleaned = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // Use to_ascii_lowercase() to preserve exact UTF-8 byte offsets
    let lower = cleaned.to_ascii_lowercase();
    for marker in [" feat.", " feat ", " ft.", " ft "] {
        if let Some(idx) = lower.find(marker) {
            let prefix = cleaned[..idx].trim();
            if !prefix.is_empty() {
                return prefix.to_string();
            }
        }
    }
    if cleaned.is_empty() {
        title.to_string()
    } else {
        cleaned
    }
}

fn clean_lyric_artist(raw: &str) -> String {
    let mut s = strip_zero_width(raw).trim().to_string();
    let lower_ascii = s.to_ascii_lowercase();
    if s.is_empty()
        || lower_ascii == "unknown"
        || lower_ascii == "unknown artist"
        || lower_ascii == "youtube"
        || lower_ascii == "bilibili up"
    {
        return String::new();
    }
    if lower_ascii.ends_with(" - topic") {
        let new_len = s.len().saturating_sub(" - topic".len());
        s.truncate(new_len);
    }
    s.trim().to_string()
}

fn norm_for_match(s: &str) -> String {
    let stripped = strip_zero_width(s).to_lowercase().replace("explicit", "");
    stripped
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn has_remix_or_inst_marker(s: &str) -> bool {
    let lower = s.to_lowercase();
    [
        "remix",
        "伴奏",
        "instrumental",
        "karaoke",
        "1.1x",
        "1.2x",
        "0.8x",
        "0.9x",
        "sped up",
        "slowed",
        "dj版",
        "dj ",
    ]
    .iter()
    .any(|m| lower.contains(m))
}

fn score_lyric_candidate(
    target_title: &str,
    core_title: &str,
    target_artist: &str,
    target_dur_ms: i64,
    cand_title: &str,
    cand_artist: &str,
    cand_dur_ms: i64,
) -> i32 {
    let nt_full = norm_for_match(target_title);
    let nt_core = norm_for_match(core_title);
    let nc_title = norm_for_match(cand_title);
    if nc_title.is_empty() || (nt_full.is_empty() && nt_core.is_empty()) {
        return -100;
    }

    // Reject Remix / Instrumental / Sped-up variants when the target track is the original
    if !has_remix_or_inst_marker(target_title) && has_remix_or_inst_marker(cand_title) {
        return -100;
    }

    let cand_core = norm_for_match(&strip_feat_and_brackets(cand_title));

    let mut score: i32;
    if nc_title == nt_full
        || (!nt_core.is_empty() && (nc_title == nt_core || cand_core == nt_core))
    {
        score = 60;
    } else if (nt_core.chars().count() >= 2
        && (nc_title.contains(&nt_core)
            || (nc_title.chars().count() >= 2 && nt_full.contains(&nc_title))))
        || (cand_core.chars().count() >= 2 && nt_full.contains(&cand_core))
    {
        score = 40;
    } else {
        return -100;
    }

    if !target_artist.is_empty() {
        let na = norm_for_match(target_artist);
        let nca = norm_for_match(cand_artist);
        if !na.is_empty() && !nca.is_empty() {
            if nca == na || nca.contains(&na) || na.contains(&nca) {
                score += 35;
            } else {
                // Reject cross-artist collisions (e.g. generic titles like "Home" / "Intro")
                return -100;
            }
        }
    }

    if target_dur_ms > 10_000 && cand_dur_ms > 10_000 {
        let diff_sec = (target_dur_ms - cand_dur_ms).abs() / 1000;
        if diff_sec <= 3 {
            score += 30;
        } else if diff_sec <= 8 {
            score += 20;
        } else if diff_sec <= 15 {
            score += 8;
        } else if diff_sec > 25 {
            score -= 40;
        }
    }

    score
}

fn parse_lrc_line_timestamp_end(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('[') {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut pos = 0usize;
    let mut matched_any = false;
    while pos < bytes.len() && bytes[pos] == b'[' {
        let Some(rel_close) = trimmed[pos..].find(']') else {
            break;
        };
        let close = rel_close + pos;
        let inside = &trimmed[pos + 1..close];
        let mut parts = inside.split(':');
        let valid_ts = match (parts.next(), parts.next(), parts.next()) {
            (Some(min_part), Some(sec_part), None) => {
                !min_part.is_empty()
                    && min_part.chars().all(|c| c.is_ascii_digit())
                    && !sec_part.is_empty()
                    && sec_part
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.' || c == ':')
            }
            (Some(min_part), Some(sec_part), Some(ms_part)) => {
                !min_part.is_empty()
                    && min_part.chars().all(|c| c.is_ascii_digit())
                    && !sec_part.is_empty()
                    && sec_part.chars().all(|c| c.is_ascii_digit())
                    && !ms_part.is_empty()
                    && ms_part.chars().all(|c| c.is_ascii_digit())
            }
            _ => false,
        };
        if !valid_ts {
            if matched_any {
                // e.g. `[00:15.20][Hook] Yeah` — keep `[Hook] Yeah` as content
                break;
            }
            return None;
        }
        matched_any = true;
        pos = close + 1;
    }
    if matched_any {
        let leading_ws = line.len() - trimmed.len();
        Some(leading_ws + pos)
    } else {
        None
    }
}

fn is_credit_or_placeholder_line(content: &str) -> bool {
    let t = content.trim();
    if t.is_empty() || t == "//" {
        return true;
    }
    let lower = t.to_lowercase();
    if lower.contains("暂无歌词")
        || lower.contains("纯音乐，请欣赏")
        || lower.contains("纯音乐 请欣赏")
        || lower.contains("此歌曲为没有填词的纯音乐")
        || lower == "no lyrics"
    {
        return true;
    }
    let prefixes = [
        "作词",
        "作曲",
        "编曲",
        "词",
        "曲",
        "混音",
        "母带",
        "制作人",
        "监制",
        "录音",
        "和声",
        "吉他",
        "出品",
        "发行",
        "lyricist",
        "composer",
        "arranger",
        "producer",
    ];
    for p in prefixes {
        if let Some(rest) = lower.strip_prefix(p) {
            let rest_t = rest.trim_start();
            if rest_t.starts_with(':')
                || rest_t.starts_with('：')
                || rest_t.starts_with('/')
            {
                return true;
            }
        }
    }
    false
}

fn has_synced_timestamps(lrc: &str) -> bool {
    let mut timed_lines = 0usize;
    for line in lrc.lines() {
        if let Some(idx) = parse_lrc_line_timestamp_end(line) {
            let content = line[idx..].trim();
            if !content.is_empty() {
                timed_lines += 1;
                if timed_lines >= 2 {
                    return true;
                }
            }
        }
    }
    false
}

fn is_meaningful_lyrics(lrc: &str) -> bool {
    let trimmed = lrc.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut real_lines = 0usize;
    for raw_line in trimmed.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        // Skip LRC metadata tags like [ti:...], [ar:...], [offset:0]
        if line.starts_with('[') && line.ends_with(']') && parse_lrc_line_timestamp_end(line).is_none()
        {
            continue;
        }
        let content = match parse_lrc_line_timestamp_end(line) {
            Some(end) => line[end..].trim(),
            None => line,
        };
        if content.is_empty() || is_credit_or_placeholder_line(content) {
            continue;
        }
        real_lines += 1;
        if real_lines >= 2 {
            return true;
        }
    }
    false
}

async fn fetch_lrclib_candidates(
    direct_client: &Client,
    proxy_client: Option<&Client>,
    query_title: &str,
    clean_title: &str,
    core_title: &str,
    clean_artist: &str,
    duration_ms: i64,
) -> (Option<String>, Option<String>, bool) {
    let query = if clean_artist.is_empty() {
        query_title.to_string()
    } else {
        format!("{} {}", query_title, clean_artist)
    };
    let url = format!(
        "https://lrclib.net/api/search?q={}",
        urlencoding::encode(query.trim())
    );

    // Prefer proxy client first for overseas lrclib.net when configured, fallback to direct
    let clients: Vec<&Client> = match proxy_client {
        Some(p) => vec![p, direct_client],
        None => vec![direct_client],
    };

    let mut arr_opt: Option<Vec<Value>> = None;
    for c in clients {
        if let Ok(resp) = c.get(&url).send().await {
            if resp.status().is_success() {
                if let Ok(parsed) = resp.json::<Vec<Value>>().await {
                    arr_opt = Some(parsed);
                    break;
                }
            } else if resp.status().as_u16() >= 500 {
                // Server 503 overload: don't burn another client timeout on the same 503
                break;
            }
        }
    }

    let Some(arr) = arr_opt else {
        return (None, None, false);
    };

    let mut best_synced: Option<(i32, String)> = None;
    let mut best_plain: Option<(i32, String)> = None;

    for item in &arr {
        let cand_title = item.get("trackName").and_then(|v| v.as_str()).unwrap_or("");
        let cand_artist = item
            .get("artistName")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let cand_dur_ms = item
            .get("duration")
            .and_then(|v| v.as_f64())
            .map(|s| (s * 1000.0) as i64)
            .unwrap_or(0);

        let score = score_lyric_candidate(
            clean_title,
            core_title,
            clean_artist,
            duration_ms,
            cand_title,
            cand_artist,
            cand_dur_ms,
        );
        if score < 25 {
            continue;
        }

        if let Some(synced) = item.get("syncedLyrics").and_then(|v| v.as_str()) {
            let norm = synced.replace("\r\n", "\n");
            if has_synced_timestamps(&norm) && is_meaningful_lyrics(&norm) {
                if best_synced.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                    best_synced = Some((score, norm));
                }
            }
        }

        if let Some(plain) = item.get("plainLyrics").and_then(|v| v.as_str()) {
            let norm = plain.replace("\r\n", "\n");
            if is_meaningful_lyrics(&norm) {
                if best_plain.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                    best_plain = Some((score, norm));
                }
            }
        }
    }

    (
        best_synced.map(|(_, s)| s),
        best_plain.map(|(_, s)| s),
        true,
    )
}

fn decode_html_entities(s: &str) -> String {
    let named = s
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">");

    // Decode numeric entities like &#39;, &#40;, &#x27;, &#10;, then &amp; last
    let mut out = String::with_capacity(named.len());
    let bytes = named.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' && i + 3 < bytes.len() && bytes[i + 1] == b'#' {
            if let Some(rel_semi) = named[i + 2..].find(';') {
                if rel_semi > 0 && rel_semi <= 8 {
                    let num_str = &named[i + 2..i + 2 + rel_semi];
                    let code_opt = if let Some(hex) =
                        num_str.strip_prefix('x').or_else(|| num_str.strip_prefix('X'))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        num_str.parse::<u32>().ok()
                    };
                    if let Some(code) = code_opt {
                        if code == 13 {
                            i += 3 + rel_semi;
                            continue;
                        }
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                            i += 3 + rel_semi;
                            continue;
                        }
                    }
                }
            }
        }
        let ch = named[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }

    out.replace("&amp;", "&")
}

fn clean_qq_translation(raw_trans: &str) -> String {
    let decoded = decode_html_entities(raw_trans).replace("\r\n", "\n");
    let mut lines = Vec::new();
    for line in decoded.lines() {
        if let Some(end) = parse_lrc_line_timestamp_end(line) {
            let content = line[end..].trim();
            if content.is_empty() || content == "//" {
                continue;
            }
            lines.push(line.to_string());
        }
    }
    lines.join("\n")
}

async fn qq_search_songs(client: &Client, query: &str, limit: usize) -> Option<Vec<Value>> {
    let body = json!({
        "music.search.SearchCgiService": {
            "method": "DoSearchForQQMusicDesktop",
            "module": "music.search.SearchCgiService",
            "param": {
                "query": query,
                "num_per_page": limit,
                "page_num": 1,
                "search_type": 0
            }
        }
    });
    let resp = client
        .post("https://u.y.qq.com/cgi-bin/musicu.fcg")
        .header("Referer", "https://y.qq.com/")
        .json(&body)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data = resp.json::<Value>().await.ok()?;
    data.pointer("/music.search.SearchCgiService/data/body/song/list")
        .and_then(|v| v.as_array())
        .cloned()
}

fn contains_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        ('\u{4E00}'..='\u{9FFF}').contains(&c)
            || ('\u{3400}'..='\u{4DBF}').contains(&c)
            || ('\u{3040}'..='\u{30FF}').contains(&c)
            || ('\u{AC00}'..='\u{D7AF}').contains(&c)
    })
}

fn extract_feat_artist(raw_title: &str) -> Option<String> {
    let clean = strip_zero_width(raw_title);
    let lower = clean.to_ascii_lowercase();
    for marker in ["(feat.", "(ft.", "[feat.", "[ft.", " feat.", " ft."] {
        if let Some(idx) = lower.find(marker) {
            let after = &clean[idx + marker.len()..];
            let end_rel = after
                .find(|c| matches!(c, ')' | ']' | '）' | '】'))
                .unwrap_or(after.len());
            let feat_raw = after[..end_rel].trim();
            let norm = norm_for_match(feat_raw);
            if !norm.is_empty() {
                return Some(norm);
            }
        }
    }
    None
}

fn clean_album_for_fingerprint(raw_album: &str, clean_title: &str) -> Option<String> {
    let al = clean_lyric_title(raw_album);
    let lower = al.to_ascii_lowercase();
    if al.is_empty()
        || matches!(
            lower.as_str(),
            "single" | "album" | "ep" | "youtube" | "bilibili" | "local audio" | "unknown"
        )
    {
        return None;
    }
    let nal = norm_for_match(&al);
    let ntitle = norm_for_match(clean_title);
    if nal.chars().count() < 2 || nal == ntitle {
        return None;
    }
    Some(al)
}

async fn resolve_cjk_title_via_itunes(
    direct_client: &Client,
    proxy_client: Option<&Client>,
    clean_title: &str,
    core_title: &str,
    clean_artist: &str,
    duration_ms: i64,
) -> Option<String> {
    let term = format!("{} {}", core_title, clean_artist);
    let search_url = format!(
        "https://itunes.apple.com/search?term={}&media=music&entity=song&limit=5",
        urlencoding::encode(term.trim())
    );

    let mut search_data: Option<Value> = None;
    let mut active_client = direct_client;
    if let Ok(resp) = direct_client.get(&search_url).send().await {
        if resp.status().is_success() {
            search_data = resp.json::<Value>().await.ok();
        }
    }
    if search_data.is_none() {
        if let Some(p_client) = proxy_client {
            if let Ok(resp) = p_client.get(&search_url).send().await {
                if resp.status().is_success() {
                    search_data = resp.json::<Value>().await.ok();
                    if search_data.is_some() {
                        active_client = p_client;
                    }
                }
            }
        }
    }

    let arr = search_data?.get("results")?.as_array()?.clone();
    let mut best_tid: Option<(i32, i64)> = None;
    for item in &arr {
        let tid = item.get("trackId").and_then(|v| v.as_i64()).unwrap_or(0);
        if tid <= 0 {
            continue;
        }
        let cand_title = item.get("trackName").and_then(|v| v.as_str()).unwrap_or("");
        let cand_artist = item
            .get("artistName")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let cand_dur_ms = item
            .get("trackTimeMillis")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);

        let score = score_lyric_candidate(
            clean_title,
            core_title,
            clean_artist,
            duration_ms,
            cand_title,
            cand_artist,
            cand_dur_ms,
        );
        if score >= 60 && best_tid.map(|(s, _)| score > s).unwrap_or(true) {
            best_tid = Some((score, tid));
        }
    }

    let (_, track_id) = best_tid?;
    let lookup_url = format!(
        "https://itunes.apple.com/lookup?id={}&country=CN&lang=zh_cn",
        track_id
    );
    let resp = active_client.get(&lookup_url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let lookup_data = resp.json::<Value>().await.ok()?;
    let cn_raw = lookup_data
        .pointer("/results/0/trackName")
        .and_then(|v| v.as_str())?;
    let cn_clean = clean_lyric_title(cn_raw);
    if !cn_clean.is_empty() && contains_cjk(&cn_clean) {
        Some(cn_clean)
    } else {
        None
    }
}

fn pick_unique_album_fingerprint_mid(
    songs: &[Value],
    clean_title: &str,
    clean_artist: &str,
    clean_album: &str,
    duration_ms: i64,
    track_no: i64,
    feat_hint: Option<&str>,
) -> Option<String> {
    let na = norm_for_match(clean_artist);
    let nal = norm_for_match(clean_album);
    if na.is_empty() || nal.chars().count() < 2 || duration_ms <= 30_000 {
        return None;
    }

    // Tuple: (mid, index_album, abs_diff_ms)
    let mut matches: Vec<(String, i64, i64)> = Vec::new();

    for item in songs {
        let Some(mid) = item
            .get("mid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let cand_title = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if !has_remix_or_inst_marker(clean_title) && has_remix_or_inst_marker(cand_title) {
            continue;
        }

        let singers: Vec<&str> = item
            .get("singer")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let joined_singers = singers.join(" / ");
        let nca = norm_for_match(&joined_singers);
        if nca.is_empty() || !(nca == na || nca.contains(&na) || na.contains(&nca)) {
            continue;
        }

        let cand_album = item
            .pointer("/album/name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let ncal = norm_for_match(cand_album);
        if ncal.is_empty() || !(ncal == nal || ncal.starts_with(&nal) || nal.starts_with(&ncal)) {
            continue;
        }

        let cand_dur_ms = item
            .get("interval")
            .and_then(|v| v.as_i64())
            .map(|s| s * 1000)
            .unwrap_or(0);
        let diff_ms = (cand_dur_ms - duration_ms).abs();
        if cand_dur_ms <= 0 || diff_ms > 3_000 {
            continue;
        }

        let cand_has_feat_tag = {
            let tl = cand_title.to_ascii_lowercase();
            tl.contains("feat.") || tl.contains("ft.")
        };

        if let Some(f_norm) = feat_hint {
            if singers.len() < 2 && !cand_has_feat_tag {
                continue;
            }
            // If both target feat and extra singer(s) are pure ASCII, require name agreement
            if f_norm.is_ascii() {
                let extra_norms: Vec<String> = singers
                    .iter()
                    .map(|s| norm_for_match(s))
                    .filter(|sn| !sn.is_empty() && *sn != na)
                    .collect();
                let all_extra_ascii =
                    !extra_norms.is_empty() && extra_norms.iter().all(|sn| sn.is_ascii());
                if all_extra_ascii {
                    let cand_title_norm = norm_for_match(cand_title);
                    let hit = extra_norms
                        .iter()
                        .any(|sn| sn == f_norm || sn.contains(f_norm) || f_norm.contains(sn))
                        || cand_title_norm.contains(f_norm);
                    if !hit {
                        continue;
                    }
                }
            }
        } else if cand_has_feat_tag {
            continue;
        }

        let idx_album = item
            .get("index_album")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        matches.push((mid.to_string(), idx_album, diff_ms));
    }

    if track_no > 1 {
        let exact_track: Vec<&(String, i64, i64)> =
            matches.iter().filter(|(_, idx, _)| *idx == track_no).collect();
        if exact_track.len() == 1 {
            return Some(exact_track[0].0.clone());
        }
    }

    if matches.len() == 1 {
        return Some(matches[0].0.clone());
    }

    None
}

#[allow(clippy::too_many_arguments)]
async fn fetch_qq_album_fingerprint_lyrics(
    direct_client: &Client,
    proxy_client: Option<&Client>,
    raw_title: &str,
    clean_title: &str,
    clean_artist: &str,
    raw_album: &str,
    duration_ms: i64,
    track_no: i64,
    plain_fallback: &mut Option<(String, String)>,
) -> Option<(String, String)> {
    let clean_album = clean_album_for_fingerprint(raw_album, clean_title)?;
    let feat_hint = extract_feat_artist(raw_title);
    let query = format!("{} {}", clean_artist, clean_album);

    let mut songs_opt = qq_search_songs(direct_client, query.trim(), 25).await;
    let mut active_client = direct_client;
    if songs_opt.as_ref().map(|v| v.is_empty()).unwrap_or(true) {
        if let Some(p_client) = proxy_client {
            let p_songs = qq_search_songs(p_client, query.trim(), 25).await;
            if p_songs.as_ref().map(|v| !v.is_empty()).unwrap_or(false) {
                songs_opt = p_songs;
                active_client = p_client;
            }
        }
    }

    let songs = songs_opt?;
    let mid = pick_unique_album_fingerprint_mid(
        &songs,
        clean_title,
        clean_artist,
        &clean_album,
        duration_ms,
        track_no,
        feat_hint.as_deref(),
    )?;

    let (lrc, tlyric) = qq_download_lyric(active_client, &mid).await?;
    if has_synced_timestamps(&lrc) && is_meaningful_lyrics(&lrc) {
        return Some((lrc, tlyric));
    }
    if plain_fallback.is_none() && is_meaningful_lyrics(&lrc) {
        *plain_fallback = Some((lrc, tlyric));
    }
    None
}

async fn qq_download_lyric(client: &Client, songmid: &str) -> Option<(String, String)> {
    let url = format!(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={}&format=json&nobase64=1",
        urlencoding::encode(songmid)
    );
    let resp = client
        .get(&url)
        .header("Referer", "https://y.qq.com/")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data = resp.json::<Value>().await.ok()?;
    let raw_lrc = data.get("lyric").and_then(|v| v.as_str()).unwrap_or("");
    let raw_trans = data.get("trans").and_then(|v| v.as_str()).unwrap_or("");
    let lrc = decode_html_entities(raw_lrc)
        .trim_start_matches('\u{FEFF}')
        .replace("\r\n", "\n");
    let tlyric = clean_qq_translation(raw_trans);
    Some((lrc, tlyric))
}

#[allow(clippy::too_many_arguments)]
async fn fetch_qq_synced_lyrics(
    direct_client: &Client,
    proxy_client: Option<&Client>,
    query_title: &str,
    clean_title: &str,
    core_title: &str,
    clean_artist: &str,
    duration_ms: i64,
    plain_fallback: &mut Option<(String, String)>,
) -> Option<(String, String)> {
    let query = if clean_artist.is_empty() {
        query_title.to_string()
    } else {
        format!("{} {}", query_title, clean_artist)
    };

    let mut songs_opt = qq_search_songs(direct_client, query.trim(), 8).await;
    let mut active_client = direct_client;
    if songs_opt.as_ref().map(|v| v.is_empty()).unwrap_or(true) {
        if let Some(p_client) = proxy_client {
            let p_songs = qq_search_songs(p_client, query.trim(), 8).await;
            if p_songs.as_ref().map(|v| !v.is_empty()).unwrap_or(false) {
                songs_opt = p_songs;
                active_client = p_client;
            }
        }
    }

    let songs = songs_opt?;
    let mut scored: Vec<(i32, String)> = Vec::new();
    for item in &songs {
        let Some(mid) = item
            .get("mid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let cand_title = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let cand_artist = item
            .get("singer")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .unwrap_or_default();
        let cand_dur_ms = item
            .get("interval")
            .and_then(|v| v.as_i64())
            .map(|s| s * 1000)
            .unwrap_or(0);

        let score = score_lyric_candidate(
            clean_title,
            core_title,
            clean_artist,
            duration_ms,
            cand_title,
            &cand_artist,
            cand_dur_ms,
        );
        if score >= 25 {
            scored.push((score, mid.to_string()));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0));

    for (_, mid) in scored.into_iter().take(2) {
        if let Some((lrc, tlyric)) = qq_download_lyric(active_client, &mid).await {
            if has_synced_timestamps(&lrc) && is_meaningful_lyrics(&lrc) {
                return Some((lrc, tlyric));
            }
            if plain_fallback.is_none() && is_meaningful_lyrics(&lrc) {
                *plain_fallback = Some((lrc, tlyric));
            }
        }
    }

    None
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }

    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() {
        return Some(Vec::new());
    }

    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;

    for b in clean {
        if b == b'=' {
            break;
        }
        let v = val(b)? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

async fn kugou_search_candidates(
    client: &Client,
    keyword: &str,
    duration_ms: i64,
) -> Option<Vec<Value>> {
    let dur = if duration_ms > 0 { duration_ms } else { 0 };
    let url = format!(
        "http://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={}&duration={}&hash=",
        urlencoding::encode(keyword),
        dur
    );
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data = resp.json::<Value>().await.ok()?;
    data.get("candidates")
        .and_then(|v| v.as_array())
        .cloned()
}

async fn kugou_download_lrc(client: &Client, id: &str, accesskey: &str) -> Option<String> {
    let url = format!(
        "http://lyrics.kugou.com/download?ver=1&client=pc&id={}&accesskey={}&fmt=lrc&charset=utf8",
        urlencoding::encode(id),
        urlencoding::encode(accesskey)
    );
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data = resp.json::<Value>().await.ok()?;
    let b64 = data.get("content").and_then(|v| v.as_str())?;
    let bytes = decode_base64(b64)?;
    let text = String::from_utf8_lossy(&bytes);
    Some(
        text.trim_start_matches('\u{FEFF}')
            .replace("\r\n", "\n"),
    )
}

#[allow(clippy::too_many_arguments)]
async fn fetch_kugou_synced_lyrics(
    direct_client: &Client,
    proxy_client: Option<&Client>,
    query_title: &str,
    clean_title: &str,
    core_title: &str,
    clean_artist: &str,
    duration_ms: i64,
    plain_fallback: &mut Option<(String, String)>,
) -> Option<String> {
    let keyword = if clean_artist.is_empty() {
        query_title.to_string()
    } else {
        format!("{} - {}", clean_artist, query_title)
    };

    let mut cands_opt = kugou_search_candidates(direct_client, keyword.trim(), duration_ms).await;
    let mut active_client = direct_client;
    if cands_opt.as_ref().map(|v| v.is_empty()).unwrap_or(true) {
        if let Some(p_client) = proxy_client {
            let p_cands = kugou_search_candidates(p_client, keyword.trim(), duration_ms).await;
            if p_cands.as_ref().map(|v| !v.is_empty()).unwrap_or(false) {
                cands_opt = p_cands;
                active_client = p_client;
            }
        }
    }

    let cands = cands_opt?;
    let mut scored: Vec<(i32, String, String)> = Vec::new();
    for item in &cands {
        let Some(id) = item
            .get("id")
            .and_then(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(accesskey) = item
            .get("accesskey")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let cand_title = item.get("song").and_then(|v| v.as_str()).unwrap_or("");
        let cand_artist = item.get("singer").and_then(|v| v.as_str()).unwrap_or("");
        let cand_dur_ms = item.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);

        let score = score_lyric_candidate(
            clean_title,
            core_title,
            clean_artist,
            duration_ms,
            cand_title,
            cand_artist,
            cand_dur_ms,
        );
        if score >= 25 {
            scored.push((score, id, accesskey.to_string()));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0));

    for (_, id, accesskey) in scored.into_iter().take(2) {
        if let Some(lrc) = kugou_download_lrc(active_client, &id, &accesskey).await {
            if has_synced_timestamps(&lrc) && is_meaningful_lyrics(&lrc) {
                return Some(lrc);
            }
            if plain_fallback.is_none() && is_meaningful_lyrics(&lrc) {
                *plain_fallback = Some((lrc, String::new()));
            }
        }
    }

    None
}

fn format_lyric_response(lrc: &str, tlyric: &str) -> Value {
    json!({
        "code": 200,
        "lrc": { "version": 1, "lyric": lrc },
        "tlyric": { "version": 1, "lyric": tlyric },
        "romalrc": { "version": 1, "lyric": "" }
    })
}

fn format_lyric_response_with_meta(
    lrc: &str,
    tlyric: &str,
    target_lang: &str,
    source: &str,
    needs_translation: bool,
    translation_error: bool,
) -> Value {
    json!({
        "code": 200,
        "lrc": { "version": 1, "lyric": lrc },
        "tlyric": { "version": 1, "lyric": tlyric },
        "romalrc": { "version": 1, "lyric": "" },
        "translationLang": target_lang,
        "translationSource": source,
        "needsTranslation": needs_translation,
        "translationError": translation_error
    })
}

// ----------------------------------------------------------------------------
// On-Demand Lyric Translation (Free Google Translate + SQLite Persistent Cache)
// ----------------------------------------------------------------------------

const LYRIC_SAME_LANG_SENTINEL: &str = "__oto_same_lang__";
const TRANSLATE_MAX_LINES_PER_BATCH: usize = 24;
const TRANSLATE_MAX_BYTES_PER_BATCH: usize = 1400;

pub fn normalize_lyric_target_lang(raw: &str) -> String {
    let trimmed = raw.trim().replace('_', "-");
    if trimmed.is_empty() {
        return "zh-CN".to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "zh" | "zh-cn" | "zh-hans" | "zh-sg" => "zh-CN".to_string(),
        "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant" => "zh-TW".to_string(),
        "en" => "en".to_string(),
        "ja" | "jp" => "ja".to_string(),
        "ko" | "kr" => "ko".to_string(),
        "fr" => "fr".to_string(),
        "de" => "de".to_string(),
        "es" => "es".to_string(),
        "ru" => "ru".to_string(),
        "pt" => "pt".to_string(),
        "it" => "it".to_string(),
        _ => {
            if let Some((prefix, _)) = lower.split_once('-') {
                match prefix {
                    "en" | "ja" | "ko" | "fr" | "de" | "es" | "ru" | "pt" | "it" => {
                        return prefix.to_string();
                    }
                    _ => {}
                }
            }
            let valid = lower.len() >= 2
                && lower.len() <= 10
                && lower
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-');
            if valid {
                trimmed
            } else {
                "zh-CN".to_string()
            }
        }
    }
}

fn hash_lyric_source(lrc: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in lrc.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSourceLine {
    timestamps: Vec<String>,
    text: String,
    translatable: bool,
}

fn parse_leading_lrc_timestamps(line: &str) -> (Vec<String>, &str) {
    let bytes = line.as_bytes();
    let mut pos = 0usize;
    let mut stamps = Vec::new();

    while pos < bytes.len() && bytes[pos] == b'[' {
        let Some(rel_end) = line[pos + 1..].find(']') else {
            break;
        };
        let end = pos + 1 + rel_end;
        let inner = &line[pos + 1..end];
        if let Some(norm) = normalize_lrc_timestamp_inner(inner) {
            stamps.push(norm);
            pos = end + 1;
        } else {
            break;
        }
    }

    (stamps, &line[pos..])
}

fn normalize_lrc_timestamp_inner(inner: &str) -> Option<String> {
    let (min_str, rest) = inner.split_once(':')?;
    if min_str.is_empty() || !min_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (sec_str, ms_opt) = if let Some((s, m)) = rest.split_once('.') {
        (s, Some(m))
    } else if let Some((s, m)) = rest.split_once(':') {
        (s, Some(m))
    } else {
        (rest, None)
    };
    if sec_str.is_empty() || !sec_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms_digits = if let Some(m) = ms_opt {
        if !m.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        m
    } else {
        ""
    };

    let min_pad = if min_str.len() < 2 {
        format!("{:0>2}", min_str)
    } else {
        min_str.to_string()
    };
    let sec_pad = if sec_str.len() < 2 {
        format!("{:0>2}", sec_str)
    } else {
        sec_str.to_string()
    };
    let mut valid_ms = ms_digits.to_string();
    while valid_ms.len() < 2 {
        valid_ms.push('0');
    }
    valid_ms.truncate(2);

    Some(format!("[{}:{}.{}]", min_pad, sec_pad, valid_ms))
}

fn is_lrc_meta_tag_line(line: &str) -> bool {
    let trimmed = line.trim();
    if !(trimmed.starts_with('[') && trimmed.ends_with(']')) {
        return false;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let Some((tag, _)) = inner.split_once(':') else {
        return false;
    };
    !tag.is_empty() && tag.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_skippable_lyric_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "//" || trimmed == "纯音乐，请欣赏" {
        return true;
    }
    if !trimmed.chars().any(|c| c.is_alphabetic()) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let credit_prefixes = [
        "作词:",
        "作词：",
        "作曲:",
        "作曲：",
        "编曲:",
        "编曲：",
        "制作人:",
        "制作人：",
        "混音:",
        "混音：",
        "母带:",
        "母带：",
        "和声:",
        "和声：",
        "词:",
        "词：",
        "曲:",
        "曲：",
        "lyrics by:",
        "composed by:",
        "produced by:",
        "arranged by:",
    ];
    if credit_prefixes.iter().any(|p| lower.starts_with(p)) && trimmed.chars().count() <= 48 {
        return true;
    }
    false
}

fn parse_lrc_for_translation(lrc: &str) -> (bool, Vec<ParsedSourceLine>) {
    let mut synced_lines = Vec::new();
    for raw_line in lrc.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (stamps, rest) = parse_leading_lrc_timestamps(trimmed);
        if !stamps.is_empty() {
            let content = rest.trim();
            if content.is_empty() {
                continue;
            }
            synced_lines.push(ParsedSourceLine {
                timestamps: stamps,
                text: content.to_string(),
                translatable: !is_skippable_lyric_text(content),
            });
        }
    }

    if synced_lines.len() >= 2 {
        return (true, synced_lines);
    }

    // Plain-text fallback matching frontend `parseLyric(..., { allowPlainFallback: true })`
    let mut plain_lines = Vec::new();
    for raw_line in lrc.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || is_lrc_meta_tag_line(trimmed) {
            continue;
        }
        let (_, rest) = parse_leading_lrc_timestamps(trimmed);
        let content = rest.trim();
        if content.is_empty() {
            continue;
        }
        plain_lines.push(ParsedSourceLine {
            timestamps: Vec::new(),
            text: content.to_string(),
            translatable: !is_skippable_lyric_text(content),
        });
    }

    if plain_lines.len() > synced_lines.len() {
        (false, plain_lines)
    } else if !synced_lines.is_empty() {
        (true, synced_lines)
    } else {
        (false, plain_lines)
    }
}

#[derive(Default)]
struct ScriptCounts {
    han: usize,
    kana: usize,
    hangul: usize,
    latin: usize,
    other_alpha: usize,
}

impl ScriptCounts {
    fn add_text(&mut self, text: &str) {
        for ch in text.chars() {
            match ch {
                '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' => {
                    self.han += 1;
                }
                '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' => {
                    self.kana += 1;
                }
                '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' => {
                    self.hangul += 1;
                }
                'a'..='z' | 'A'..='Z' | '\u{00C0}'..='\u{024F}' => {
                    self.latin += 1;
                }
                c if c.is_alphabetic() => {
                    self.other_alpha += 1;
                }
                _ => {}
            }
        }
    }

    fn total(&self) -> usize {
        self.han + self.kana + self.hangul + self.latin + self.other_alpha
    }

    fn matches_target_lang(&self, target_lang: &str) -> bool {
        let total = self.total();
        if total == 0 {
            return true;
        }
        match target_lang {
            "zh-CN" | "zh-TW" => {
                // Avoid misclassifying Japanese kanji-heavy lyrics as Chinese by requiring near-zero kana
                self.han * 100 >= total * 55
                    && self.kana * 100 < total * 2
                    && self.hangul * 100 < total * 2
            }
            "ja" => self.kana * 100 >= total * 15,
            "ko" => self.hangul * 100 >= total * 30,
            _ => false,
        }
    }
}

fn is_already_bilingual_synced(lines: &[ParsedSourceLine], target_lang: &str) -> bool {
    let mut by_ts: HashMap<&str, Vec<&str>> = HashMap::new();
    for line in lines {
        if !line.translatable {
            continue;
        }
        for ts in &line.timestamps {
            by_ts.entry(ts.as_str()).or_default().push(line.text.as_str());
        }
    }
    let mut dup_total = 0usize;
    let mut dup_with_target = 0usize;
    for texts in by_ts.values() {
        if texts.len() >= 2 {
            dup_total += 1;
            let has_target = texts.iter().any(|t| {
                let mut sc = ScriptCounts::default();
                sc.add_text(t);
                sc.total() > 0 && sc.matches_target_lang(target_lang)
            });
            if has_target {
                dup_with_target += 1;
            }
        }
    }
    dup_total >= 4 && dup_with_target * 2 >= dup_total
}

fn should_skip_translation_local(
    is_synced: bool,
    lines: &[ParsedSourceLine],
    target_lang: &str,
) -> bool {
    let mut counts = ScriptCounts::default();
    let mut translatable_count = 0usize;
    for line in lines {
        if line.translatable {
            translatable_count += 1;
            counts.add_text(&line.text);
        }
    }
    if translatable_count == 0 || counts.total() == 0 {
        return true;
    }
    if is_synced && is_already_bilingual_synced(lines, target_lang) {
        return true;
    }
    counts.matches_target_lang(target_lang)
}

fn detected_lang_matches_target(detected: &str, target_lang: &str) -> bool {
    let d = normalize_lyric_target_lang(detected);
    if d == target_lang {
        return true;
    }
    // Treat Simplified/Traditional Chinese as same family to avoid redundant Chinese-to-Chinese rows
    matches!(
        (d.as_str(), target_lang),
        ("zh-CN" | "zh-TW", "zh-CN" | "zh-TW")
    )
}

fn norm_compare_line(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn parse_google_translate_response(data: &Value) -> Option<(String, Option<String>)> {
    let segments = data.get(0)?.as_array()?;
    let mut out = String::new();
    for seg in segments {
        if let Some(part) = seg.get(0).and_then(|v| v.as_str()) {
            out.push_str(part);
        }
    }
    let detected = data
        .get(2)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    Some((out, detected))
}

async fn request_google_translate_raw(
    client: &Client,
    text: &str,
    target_lang: &str,
) -> Option<(String, Option<String>)> {
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={}&dt=t",
        urlencoding::encode(target_lang)
    );
    let resp = client
        .post(&url)
        .form(&[("q", text)])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data = resp.json::<Value>().await.ok()?;
    parse_google_translate_response(&data)
}

async fn translate_chunk_with_clients(
    direct_client: &Client,
    proxy_client: Option<&Client>,
    text: &str,
    target_lang: &str,
) -> Option<(String, Option<String>)> {
    if let Some(p_client) = proxy_client {
        if let Some(res) = request_google_translate_raw(p_client, text, target_lang).await {
            return Some(res);
        }
    }
    request_google_translate_raw(direct_client, text, target_lang).await
}

enum BatchTranslateOutcome {
    Translated(HashMap<String, String>),
    SameLanguage,
    NetworkError,
}

async fn translate_unique_lines_google(
    unique_lines: &[String],
    target_lang: &str,
) -> BatchTranslateOutcome {
    if unique_lines.is_empty() {
        return BatchTranslateOutcome::SameLanguage;
    }

    let direct_client = build_direct_client(8);
    let proxy_uri = resolve_proxy(None).await;
    let proxy_client = proxy_uri
        .as_deref()
        .map(|p| build_client_with_timeout(Some(p), 8));

    let mut queue: std::collections::VecDeque<Vec<String>> = std::collections::VecDeque::new();
    let mut cur_batch: Vec<String> = Vec::new();
    let mut cur_bytes = 0usize;

    for line in unique_lines {
        let line_bytes = line.len() + 1;
        if !cur_batch.is_empty()
            && (cur_batch.len() >= TRANSLATE_MAX_LINES_PER_BATCH
                || cur_bytes + line_bytes > TRANSLATE_MAX_BYTES_PER_BATCH)
        {
            queue.push_back(std::mem::take(&mut cur_batch));
            cur_bytes = 0;
        }
        cur_batch.push(line.clone());
        cur_bytes += line_bytes;
    }
    if !cur_batch.is_empty() {
        queue.push_back(cur_batch);
    }

    let mut translated_map: HashMap<String, String> = HashMap::with_capacity(unique_lines.len());
    let mut checked_first_batch = false;

    while let Some(chunk) = queue.pop_front() {
        let joined = chunk.join("\n");
        let Some((raw_translated, detected_opt)) = translate_chunk_with_clients(
            &direct_client,
            proxy_client.as_ref(),
            &joined,
            target_lang,
        )
        .await
        else {
            return BatchTranslateOutcome::NetworkError;
        };

        let parts: Vec<String> = raw_translated
            .replace("\r\n", "\n")
            .split('\n')
            .map(|s| s.trim().to_string())
            .collect();

        // Early-exit when Google identifies the entire first batch as already in the target language
        if !checked_first_batch {
            checked_first_batch = true;
            if let Some(ref detected) = detected_opt {
                if detected_lang_matches_target(detected, target_lang) && chunk.len() >= 3 {
                    let same_count = chunk
                        .iter()
                        .zip(parts.iter())
                        .filter(|(src, dst)| norm_compare_line(src) == norm_compare_line(dst))
                        .count();
                    if same_count * 2 >= chunk.len() {
                        return BatchTranslateOutcome::SameLanguage;
                    }
                }
            }
        }

        if parts.len() == chunk.len() {
            for (src, dst) in chunk.into_iter().zip(parts.into_iter()) {
                translated_map.insert(src, dst);
            }
        } else if chunk.len() > 1 {
            // Split in half to guarantee 1:1 timestamp/line alignment without drift
            let mid = chunk.len() / 2;
            let right = chunk[mid..].to_vec();
            let left = chunk[..mid].to_vec();
            queue.push_front(right);
            queue.push_front(left);
        } else if let Some(src) = chunk.into_iter().next() {
            let merged = parts
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            translated_map.insert(src, merged);
        }
    }

    BatchTranslateOutcome::Translated(translated_map)
}

fn build_translated_lrc(
    is_synced: bool,
    lines: &[ParsedSourceLine],
    translated_map: &HashMap<String, String>,
) -> String {
    let mut out_lines = Vec::new();
    let mut meaningful_count = 0usize;

    for line in lines {
        let translated = if line.translatable {
            translated_map
                .get(&line.text)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && norm_compare_line(s) != norm_compare_line(&line.text))
        } else {
            None
        };

        if is_synced {
            if let Some(tr) = translated {
                meaningful_count += 1;
                for ts in &line.timestamps {
                    out_lines.push(format!("{}{}", ts, tr));
                }
            }
        } else if let Some(tr) = translated {
            meaningful_count += 1;
            out_lines.push(tr.to_string());
        } else {
            // Preserve exact 1:1 row index for unsynced plain lyrics; frontend treats "//" as no translation
            out_lines.push("//".to_string());
        }
    }

    if meaningful_count == 0 {
        String::new()
    } else {
        out_lines.join("\n")
    }
}

pub async fn fetch_lyrics_for_lang(
    db: &Database,
    num_id: i64,
    target_lang: Option<&str>,
) -> Value {
    let base = fetch_lyrics(db, num_id).await;
    let Some(raw_lang) = target_lang.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return base;
    };

    let norm_lang = normalize_lyric_target_lang(raw_lang);
    let lrc = base
        .pointer("/lrc/lyric")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let native_tlyric = base
        .pointer("/tlyric/lyric")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    if lrc.trim().is_empty() {
        return format_lyric_response_with_meta("", "", &norm_lang, "none", false, false);
    }

    // Prefer existing human/provider Chinese translation when targeting Simplified Chinese
    if norm_lang == "zh-CN" && !native_tlyric.trim().is_empty() {
        return format_lyric_response_with_meta(
            lrc,
            native_tlyric,
            &norm_lang,
            "native",
            false,
            false,
        );
    }

    let source_hash = hash_lyric_source(lrc);
    if let Some(cached_tr) = db.get_cached_lyric_translation(num_id, &norm_lang, &source_hash) {
        if cached_tr == LYRIC_SAME_LANG_SENTINEL {
            return format_lyric_response_with_meta(
                lrc,
                "",
                &norm_lang,
                "same_lang",
                false,
                false,
            );
        }
        return format_lyric_response_with_meta(
            lrc,
            &cached_tr,
            &norm_lang,
            "cache",
            false,
            false,
        );
    }

    let (is_synced, parsed_lines) = parse_lrc_for_translation(lrc);
    if should_skip_translation_local(is_synced, &parsed_lines, &norm_lang) {
        return format_lyric_response_with_meta(lrc, "", &norm_lang, "same_lang", false, false);
    }

    // Return original lyrics immediately without blocking on external translation HTTP
    format_lyric_response_with_meta(lrc, "", &norm_lang, "pending", true, false)
}

pub async fn translate_lyrics(db: &Database, num_id: i64, target_lang: &str) -> Value {
    let norm_lang = normalize_lyric_target_lang(target_lang);

    let (lrc, native_tlyric) = match db.get_cached_lyrics(num_id) {
        Some((lrc, tlyric)) if !lrc.trim().is_empty() => {
            (lrc, sanitize_tlyric_out(&tlyric).to_string())
        }
        _ => {
            let fetched = fetch_lyrics(db, num_id).await;
            let lrc = fetched
                .pointer("/lrc/lyric")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let tlyric = fetched
                .pointer("/tlyric/lyric")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            (lrc, tlyric)
        }
    };

    if lrc.trim().is_empty() {
        return format_lyric_response_with_meta("", "", &norm_lang, "none", false, false);
    }

    if norm_lang == "zh-CN" && !native_tlyric.trim().is_empty() {
        return format_lyric_response_with_meta(
            &lrc,
            &native_tlyric,
            &norm_lang,
            "native",
            false,
            false,
        );
    }

    let source_hash = hash_lyric_source(&lrc);
    if let Some(cached_tr) = db.get_cached_lyric_translation(num_id, &norm_lang, &source_hash) {
        if cached_tr == LYRIC_SAME_LANG_SENTINEL {
            return format_lyric_response_with_meta(
                &lrc,
                "",
                &norm_lang,
                "same_lang",
                false,
                false,
            );
        }
        return format_lyric_response_with_meta(
            &lrc,
            &cached_tr,
            &norm_lang,
            "cache",
            false,
            false,
        );
    }

    let sf_key = format!(
        "{}::lrc_tr:{}:{}:{}",
        db.base_dir.to_string_lossy(),
        num_id,
        norm_lang,
        source_hash
    );
    match acquire_inflight(&LYRIC_TRANSLATE_IN_FLIGHT, sf_key) {
        InFlightSlot::Leader(guard) => {
            let result =
                translate_lyrics_uncached(db, num_id, &lrc, &norm_lang, &source_hash).await;
            guard.finish(result.clone());
            result
        }
        InFlightSlot::Follower(mut rx) => {
            if rx.wait_for(|v| v.is_some()).await.is_ok() {
                if let Some(res) = rx.borrow().clone() {
                    return res;
                }
            }
            translate_lyrics_uncached(db, num_id, &lrc, &norm_lang, &source_hash).await
        }
    }
}

async fn translate_lyrics_uncached(
    db: &Database,
    num_id: i64,
    lrc: &str,
    norm_lang: &str,
    source_hash: &str,
) -> Value {
    let (is_synced, parsed_lines) = parse_lrc_for_translation(lrc);
    if should_skip_translation_local(is_synced, &parsed_lines, norm_lang) {
        db.save_lyric_translation(num_id, norm_lang, source_hash, LYRIC_SAME_LANG_SENTINEL);
        return format_lyric_response_with_meta(lrc, "", norm_lang, "same_lang", false, false);
    }

    // Deduplicate identical chorus lines to cut latency & guarantee consistent wording
    let mut seen = std::collections::HashSet::new();
    let mut unique_lines = Vec::new();
    for line in &parsed_lines {
        if line.translatable && seen.insert(line.text.clone()) {
            unique_lines.push(line.text.clone());
        }
    }

    match translate_unique_lines_google(&unique_lines, norm_lang).await {
        BatchTranslateOutcome::SameLanguage => {
            db.save_lyric_translation(num_id, norm_lang, source_hash, LYRIC_SAME_LANG_SENTINEL);
            format_lyric_response_with_meta(lrc, "", norm_lang, "same_lang", false, false)
        }
        BatchTranslateOutcome::NetworkError => {
            // Never persist negative cache on transient network errors so user can retry
            format_lyric_response_with_meta(lrc, "", norm_lang, "error", false, true)
        }
        BatchTranslateOutcome::Translated(map) => {
            let built = build_translated_lrc(is_synced, &parsed_lines, &map);
            if built.is_empty() {
                db.save_lyric_translation(num_id, norm_lang, source_hash, LYRIC_SAME_LANG_SENTINEL);
                format_lyric_response_with_meta(lrc, "", norm_lang, "same_lang", false, false)
            } else {
                db.save_lyric_translation(num_id, norm_lang, source_hash, &built);
                format_lyric_response_with_meta(lrc, &built, norm_lang, "google", false, false)
            }
        }
    }
}

// ----------------------------------------------------------------------------
// YouTube Direct & Bilibili Direct
// ----------------------------------------------------------------------------

async fn search_youtube_direct(db: &Database, keywords: &str, limit: usize) -> Vec<Value> {
    let proxy = resolve_proxy(None).await;
    let client = build_client(proxy.as_deref());

    // Try fast YTM search first
    if let Some(ytm_res) = search_ytm_innertube(db, &client, keywords).await {
        if let Some(songs) = ytm_res.pointer("/result/songs").and_then(|v| v.as_array()) {
            if !songs.is_empty() {
                return songs.iter().take(limit).cloned().collect();
            }
        }
    }

    // Fallback to yt-dlp flat-playlist search
    let Some((ytdlp_exe, _)) = find_ytdlp(None).await else {
        return vec![];
    };
    let query = format!("ytsearch{}:{}", limit, keywords);

    let mut args = vec![
        "--flat-playlist".to_string(),
        "-J".to_string(),
        "--no-warnings".to_string(),
        "--socket-timeout".to_string(),
        "15".to_string(),
    ];
    if let Some(ref p) = proxy {
        args.push("--proxy".to_string());
        args.push(p.clone());
    }
    args.push("--".to_string());
    args.push(query);

    #[allow(unused_mut)]
    let mut cmd = Command::new(&ytdlp_exe);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
    let Ok(output) = cmd
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
    else {
        return vec![];
    };

    let Ok(data) = serde_json::from_slice::<Value>(&output.stdout) else {
        return vec![];
    };
    let Some(entries) = data.get("entries").and_then(|v| v.as_array()) else {
        return vec![];
    };

    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(vid) = entry.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let title = entry
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("YouTube Audio")
            .to_string();
        let channel = entry
            .get("channel")
            .or_else(|| entry.get("uploader"))
            .and_then(|v| v.as_str())
            .unwrap_or("YouTube")
            .to_string();
        let duration_ms = entry
            .get("duration")
            .and_then(|v| v.as_f64())
            .map(|s| (s * 1000.0) as i64)
            .unwrap_or(210_000);
        let thumb = entry
            .get("thumbnails")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.last())
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid));
        let web_url = format!("https://www.youtube.com/watch?v={}", vid);

        let track_input = TrackInput {
            id: format!("yt:{}", vid),
            name: title,
            dt: duration_ms,
            artists: vec![ArtistItem {
                id: json!(format!("local:artist:{}", channel)),
                name: channel,
            }],
            album: Some(AlbumItem {
                id: json!("yt:album"),
                name: "YouTube".into(),
                pic_url: thumb,
            }),
            source_url: Some(web_url),
            source_type: Some("yt".into()),
            track_no: None,
            disc_no: None,
            audio_path: None,
            storage_tier: None,
            file_size: None,
        };
        if let Ok(num_id) = db.upsert_track(&track_input) {
            if let Some(t) = db.get_track_json(num_id) {
                out.push(t);
            }
        }
    }
    out
}

async fn search_bilibili_direct(db: &Database, keywords: &str, limit: usize) -> Vec<Value> {
    let proxy = resolve_proxy(None).await;
    let client = build_client(proxy.as_deref());
    let url = format!(
        "https://api.bilibili.com/x/web-interface/search/type?search_type=video&keyword={}&page=1&page_size={}",
        urlencoding::encode(keywords),
        limit
    );

    if let Ok(resp) = client
        .get(&url)
        .header("Referer", "https://www.bilibili.com/")
        .send()
        .await
    {
        if let Ok(data) = resp.json::<Value>().await {
            if let Some(list) = data.pointer("/data/result").and_then(|v| v.as_array()) {
                let mut out = Vec::new();
                for item in list {
                    let Some(bvid) = item
                        .get("bvid")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let raw_title = item
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Bilibili")
                        .replace("<em class=\"keyword\">", "")
                        .replace("</em>", "");
                    let author = item
                        .get("author")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Bilibili UP")
                        .to_string();
                    let pic = item
                        .get("pic")
                        .and_then(|v| v.as_str())
                        .map(|p| {
                            if p.starts_with("//") {
                                format!("https:{}", p)
                            } else {
                                p.to_string()
                            }
                        })
                        .unwrap_or_else(|| BLANK_COVER_URL.to_string());
                    let dur_str = item
                        .get("duration")
                        .and_then(|v| v.as_str())
                        .unwrap_or("3:30");
                    let dt = parse_colon_duration_ms(dur_str);
                    let video_url = format!("https://www.bilibili.com/video/{}", bvid);

                    let track_input = TrackInput {
                        id: format!("bili:{}", bvid),
                        name: raw_title,
                        dt,
                        artists: vec![ArtistItem {
                            id: json!(format!("local:artist:{}", author)),
                            name: author,
                        }],
                        album: Some(AlbumItem {
                            id: json!("bili:album"),
                            name: "Bilibili".into(),
                            pic_url: pic,
                        }),
                        source_url: Some(video_url),
                        source_type: Some("bili".into()),
                        track_no: None,
                        disc_no: None,
                        audio_path: None,
                        storage_tier: None,
                        file_size: None,
                    };
                    if let Ok(num_id) = db.upsert_track(&track_input) {
                        if let Some(t) = db.get_track_json(num_id) {
                            out.push(t);
                        }
                    }
                }
                if !out.is_empty() {
                    return out;
                }
            }
        }
    }
    vec![]
}

fn parse_colon_duration_ms(s: &str) -> i64 {
    let parts: Vec<i64> = s
        .split(':')
        .filter_map(|p| p.trim().parse::<i64>().ok())
        .collect();
    match parts.as_slice() {
        [m, sec] => (m * 60 + sec) * 1000,
        [h, m, sec] => (h * 3600 + m * 60 + sec) * 1000,
        _ => 210_000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lyric_stub_and_timestamp_detection() {
        // 13-char stub from LRCLIB for 保利中心
        assert!(!has_synced_timestamps("作词：CashTrippy"));
        assert!(!is_meaningful_lyrics("作词：CashTrippy"));

        // Placeholder cached lyrics
        assert!(!is_meaningful_lyrics("[00:00.00]暂无歌词"));
        assert!(!is_meaningful_lyrics(
            "[00:00.00] 作词 : A\n[00:01.00] 作曲 : B\n[00:02.00] 编曲 : C"
        ));
        assert!(!is_meaningful_lyrics(
            "[00:00.00] 词 : A\n[00:01.00] 曲 : B"
        ));

        // Adjacent non-timestamp bracket tags after valid timestamps
        let hook_lrc = "[00:12.50][Hook] 지금 나를 봐봐\n[00:16.32][合] 보여줘야겠어";
        assert!(has_synced_timestamps(hook_lrc));
        assert!(is_meaningful_lyrics(hook_lrc));

        // Valid synced LRC
        let valid_lrc = "[ti:保利中心]\n[00:03.11]词：CashTrippy\n[00:12.50]지금 나를 봐봐\n[00:16.32]보여줘야겠어\n[00:18.10]我早就已经走出了保利中心 B 座";
        assert!(has_synced_timestamps(valid_lrc));
        assert!(is_meaningful_lyrics(valid_lrc));

        // Valid multi-line plain lyrics
        let valid_plain = "词：CashTrippy\n지금 나를 봐봐\n보여줘야겠어\n我早就已经走出了保利中心 B 座";
        assert!(!has_synced_timestamps(valid_plain));
        assert!(is_meaningful_lyrics(valid_plain));
    }

    #[test]
    fn test_title_cleaning_and_candidate_scoring() {
        let raw = "\u{2060}东巴 [dongba] (feat. RICHNOMADIC)";
        let clean = clean_lyric_title(raw);
        let core = strip_feat_and_brackets(&clean);
        assert_eq!(clean, "东巴 [dongba] (feat. RICHNOMADIC)");
        assert_eq!(core, "东巴");
        assert_eq!(clean_lyric_artist("CashTrippy - Topic"), "CashTrippy");

        // Official album track (184s) beats unrelated song by same artist ("玄鸟")
        let s_dongba = score_lyric_candidate(
            &clean,
            &core,
            "CashTrippy",
            185_000,
            "东巴 (dongba)",
            "CashTrippy / RichNomadic",
            184_000,
        );
        let s_wrong = score_lyric_candidate(
            &clean,
            &core,
            "CashTrippy",
            185_000,
            "玄鸟",
            "CashTrippy",
            153_000,
        );
        assert!(s_dongba >= 90);
        assert!(s_wrong < 0);

        // Full 154s 保利中心 beats 71s snippet and DJ Remix
        let s_full = score_lyric_candidate(
            "保利中心",
            "保利中心",
            "CashTrippy",
            155_000,
            "保利中心",
            "CashTrippy",
            154_000,
        );
        let s_snippet = score_lyric_candidate(
            "保利中心",
            "保利中心",
            "CashTrippy",
            155_000,
            "保利中心",
            "CashTrippy / 热单间HEATROOM",
            71_000,
        );
        let s_remix = score_lyric_candidate(
            "保利中心",
            "保利中心",
            "CashTrippy",
            155_000,
            "保利中心 (YSL remix)",
            "YSL",
            160_000,
        );
        assert!(s_full > s_snippet + 40);
        assert!(s_remix < 25);
    }

    #[test]
    fn test_base64_and_qq_translation_cleanup() {
        let encoded = "WzAwOjEyLjUwXeS/neWIqeS4reW/gw==";
        let bytes = decode_base64(encoded).expect("valid base64");
        assert_eq!(String::from_utf8_lossy(&bytes), "[00:12.50]保利中心");

        // Turkish Unicode 'İ' (\u{0130}) must never panic on case-insensitive tag/feat stripping
        assert_eq!(clean_lyric_title("İstanbul (Official Video)"), "İstanbul");
        assert_eq!(
            strip_feat_and_brackets("İki İnsan feat. CashTrippy"),
            "İki İnsan"
        );

        // Cross-artist collision on generic title ("Home") must be rejected
        let s_cross_artist = score_lyric_candidate(
            "Home",
            "Home",
            "CashTrippy",
            180_000,
            "Home",
            "Michael Bublé",
            182_000,
        );
        assert!(s_cross_artist < 0);

        // Same-artist Remix / Sped-up must be rejected when target is original
        let s_same_artist_remix = score_lyric_candidate(
            "保利中心",
            "保利中心",
            "CashTrippy",
            155_000,
            "保利中心 (YSL remix)",
            "CashTrippy / YSL",
            156_000,
        );
        assert!(s_same_artist_remix < 0);

        let raw_trans = "[00:00.00]//\n[00:12.50]看看现在的我吧 &#40;Explicit&#41; &amp; don&apos;t stop\n[00:16.32]//";
        assert_eq!(
            clean_qq_translation(raw_trans),
            "[00:12.50]看看现在的我吧 (Explicit) & don't stop"
        );
    }

    #[test]
    fn test_cross_language_album_fingerprint_matching() {
        assert_eq!(
            extract_feat_artist("Trap Jacky Cheung (feat. KIV)").as_deref(),
            Some("kiv")
        );
        assert_eq!(extract_feat_artist("MOUTAI"), None);

        let songs = vec![
            json!({
                "mid": "004PzQMk0gYKxl",
                "name": "陷阱张学友 (feat. KIV)",
                "album": { "name": "ULTRA·超" },
                "singer": [{ "name": "PSY.P" }, { "name": "KIV" }],
                "interval": 195,
                "index_album": 8
            }),
            json!({
                "mid": "0041sf4B1YmUFO",
                "name": "是我 (feat. MULA SAKEE)",
                "album": { "name": "ULTRA·超" },
                "singer": [{ "name": "PSY.P" }, { "name": "MULA SAKEE" }],
                "interval": 222,
                "index_album": 7
            }),
            json!({
                "mid": "003pLT713LjWL1",
                "name": "我不想 (feat. KnowKnow)",
                "album": { "name": "ULTRA·超" },
                "singer": [{ "name": "PSY.P" }, { "name": "KnowKnow" }],
                "interval": 222,
                "index_album": 13
            }),
            json!({
                "mid": "002LArfy3xtvGU",
                "name": "圈点儿",
                "album": { "name": "ULTRA·超" },
                "singer": [{ "name": "PSY.P" }],
                "interval": 171,
                "index_album": 2
            }),
            json!({
                "mid": "004c8UcA1svjS8",
                "name": "就让我",
                "album": { "name": "ULTRA·超" },
                "singer": [{ "name": "PSY.P" }],
                "interval": 172,
                "index_album": 14
            }),
        ];

        // 1. Unique duration + feat match even when track_no == 1 (from flat search)
        assert_eq!(
            pick_unique_album_fingerprint_mid(
                &songs,
                "Trap Jacky Cheung (feat. KIV)",
                "PSY.P",
                "ULTRA",
                195_000,
                1,
                Some("kiv"),
            )
            .as_deref(),
            Some("004PzQMk0gYKxl")
        );

        // 2. Identical 222s duration disambiguated by ASCII featured artist
        assert_eq!(
            pick_unique_album_fingerprint_mid(
                &songs,
                "It's me (feat. MULA SAKEE)",
                "PSY.P",
                "ULTRA",
                223_000,
                1,
                Some("mulasakee"),
            )
            .as_deref(),
            Some("0041sf4B1YmUFO")
        );

        // 3. Near-identical 171s/172s solo tracks: resolved deterministically when track_no > 1,
        //    refused safely when track_no == 1 to prevent wrong-song guessing
        assert_eq!(
            pick_unique_album_fingerprint_mid(
                &songs,
                "Dredge for money",
                "PSY.P",
                "ULTRA",
                172_000,
                2,
                None,
            )
            .as_deref(),
            Some("002LArfy3xtvGU")
        );
        assert_eq!(
            pick_unique_album_fingerprint_mid(
                &songs,
                "Dredge for money",
                "PSY.P",
                "ULTRA",
                172_000,
                1,
                None,
            ),
            None
        );
    }

    #[test]
    fn lyric_translation_normalization_and_script_detection() {
        assert_eq!(normalize_lyric_target_lang(""), "zh-CN");
        assert_eq!(normalize_lyric_target_lang("zh_cn"), "zh-CN");
        assert_eq!(normalize_lyric_target_lang("zh-Hans"), "zh-CN");
        assert_eq!(normalize_lyric_target_lang("zh-TW"), "zh-TW");
        assert_eq!(normalize_lyric_target_lang("en-US"), "en");
        assert_eq!(normalize_lyric_target_lang("jp"), "ja");
        assert_eq!(normalize_lyric_target_lang("kr"), "ko");

        // Chinese lyrics -> skip when targeting zh-CN, translate when targeting en
        let zh_lrc = "[00:01.00]窗外的麻雀在电线杆上多嘴\n[00:05.00]你说这一句很有夏天的感觉\n";
        let (synced, zh_lines) = parse_lrc_for_translation(zh_lrc);
        assert!(synced);
        assert!(should_skip_translation_local(synced, &zh_lines, "zh-CN"));
        assert!(!should_skip_translation_local(synced, &zh_lines, "en"));

        // Japanese kanji-heavy lyrics MUST NOT be skipped when targeting zh-CN
        let ja_lrc = "[00:01.00]夢ならばどれほどよかったでしょう\n[00:05.00]未だにあなたのことを夢にみる\n";
        let (ja_synced, ja_lines) = parse_lrc_for_translation(ja_lrc);
        assert!(ja_synced);
        assert!(!should_skip_translation_local(ja_synced, &ja_lines, "zh-CN"));
        assert!(should_skip_translation_local(ja_synced, &ja_lines, "ja"));

        // Korean lyrics -> skip for ko, translate for zh-CN
        let ko_lrc = "[00:01.00]사랑을 했다 우리가 만나\n[00:05.00]지우지 못할 추억이 됐다\n";
        let (ko_synced, ko_lines) = parse_lrc_for_translation(ko_lrc);
        assert!(!should_skip_translation_local(ko_synced, &ko_lines, "zh-CN"));
        assert!(should_skip_translation_local(ko_synced, &ko_lines, "ko"));
    }

    #[test]
    fn lyric_translation_reconstructs_synced_and_plain_lyrics() {
        // Multi-timestamp synced LRC with credits skipped & timestamps normalized
        let lrc = "[0:01.5]作词：Someone\n[00:05.123][01:05.123]Hello world\n[00:10.00]Good night\n";
        let (synced, lines) = parse_lrc_for_translation(lrc);
        assert!(synced);
        let mut map = HashMap::new();
        map.insert("Hello world".to_string(), "你好世界".to_string());
        map.insert("Good night".to_string(), "晚安".to_string());
        let built = build_translated_lrc(synced, &lines, &map);
        assert_eq!(
            built,
            "[00:05.12]你好世界\n[01:05.12]你好世界\n[00:10.00]晚安"
        );

        // Plain unsynced lyrics keep strict line count with "//" placeholder
        let plain = "[ti:Demo]\nHello world\n♪\nGood night\n";
        let (is_synced, plain_lines) = parse_lrc_for_translation(plain);
        assert!(!is_synced);
        assert_eq!(plain_lines.len(), 3);
        let built_plain = build_translated_lrc(is_synced, &plain_lines, &map);
        assert_eq!(built_plain, "你好世界\n//\n晚安");
    }

    #[test]
    fn lyric_translation_sqlite_cache_invalidates_on_source_hash_change() {
        let dir = std::env::temp_dir().join(format!(
            "oto_lrc_tr_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Database::init_at(dir.clone()).expect("open db");
        let h1 = hash_lyric_source("[00:01.00]Hello\n[00:02.00]World");
        let h2 = hash_lyric_source("[00:01.00]Hello edited\n[00:02.00]World");
        db.save_lyric_translation(42, "zh-CN", &h1, "[00:01.00]你好\n[00:02.00]世界");
        assert_eq!(
            db.get_cached_lyric_translation(42, "zh-CN", &h1).as_deref(),
            Some("[00:01.00]你好\n[00:02.00]世界")
        );
        assert_eq!(db.get_cached_lyric_translation(42, "zh-CN", &h2), None);
        assert_eq!(db.get_cached_lyric_translation(42, "ja", &h1), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fetch_lyrics_for_lang_respects_native_cache_and_pending_states() {
        let dir = std::env::temp_dir().join(format!(
            "oto_lrc_lang_flow_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Database::init_at(dir.clone()).expect("open db");

        // 1. Track with native Chinese translation: zh-CN prefers native, ja marks pending
        let en_lrc = "[00:01.00]Hello world\n[00:05.00]Good night\n";
        let native_zh = "[00:01.00]你好世界\n[00:05.00]晚安\n";
        db.save_lyrics(101, en_lrc, native_zh);

        let res_zh = fetch_lyrics_for_lang(&db, 101, Some("zh-CN")).await;
        assert_eq!(res_zh["translationSource"], "native");
        assert_eq!(res_zh["needsTranslation"], false);
        assert_eq!(res_zh["tlyric"]["lyric"], native_zh);

        let res_ja_pending = fetch_lyrics_for_lang(&db, 101, Some("ja")).await;
        assert_eq!(res_ja_pending["translationSource"], "pending");
        assert_eq!(res_ja_pending["needsTranslation"], true);
        assert_eq!(res_ja_pending["tlyric"]["lyric"], "");

        // 2. After caching ja translation, fetch_lyrics_for_lang returns cached immediately
        let hash = hash_lyric_source(en_lrc);
        let ja_tr = "[00:01.00]こんにちは世界\n[00:05.00]おやすみ\n";
        db.save_lyric_translation(101, "ja", &hash, ja_tr);
        let res_ja_cached = fetch_lyrics_for_lang(&db, 101, Some("ja")).await;
        assert_eq!(res_ja_cached["translationSource"], "cache");
        assert_eq!(res_ja_cached["needsTranslation"], false);
        assert_eq!(res_ja_cached["tlyric"]["lyric"], ja_tr);

        // 3. Chinese track targeting zh-CN skips translation immediately
        let zh_lrc = "[00:01.00]窗外的麻雀在电线杆上多嘴\n[00:05.00]你说这一句很有夏天的感觉\n";
        db.save_lyrics(102, zh_lrc, "");
        let res_same = fetch_lyrics_for_lang(&db, 102, Some("zh-CN")).await;
        assert_eq!(res_same["translationSource"], "same_lang");
        assert_eq!(res_same["needsTranslation"], false);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
