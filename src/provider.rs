use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::Value;
use thiserror::Error;

use crate::location::resolve_location_query;
use crate::model::{
    DEFAULT_TZ_OFFSET_SECONDS, DailyForecastItem, WeatherSnapshot,
};
use crate::weather_logic::{
    apply_day_night_icon, aqi_to_grade_cn, current_unix_epoch, default_daily_forecast, default_hourly_curve,
    degree_to_compass_cn, derive_hero_sub_metric, derive_radar_summary, extract_hour_label,
    extract_short_alert_title, format_day_cn_and_date, format_tz_hhmm, format_tz_yyyy_mm_dd_hh,
    kmh_to_beaufort_scale, map_caiyun_alert_code, map_caiyun_skycon, map_chinese_condition_icon,
    map_wmo_weather_code, short_two_char_cond, short_wind_dir_cn, uv_to_desc_cn,
};

/// 自动加载 `.env` 配置文件（可通过 `WEATHER_ENV_FILE` 指定路径，已存在的系统环境变量优先）
static DOTENV_LOADED: OnceLock<()> = OnceLock::new();

pub fn load_dotenv_if_present() {
    DOTENV_LOADED.get_or_init(|| {
        let env_path = std::env::var("WEATHER_ENV_FILE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| ".env".to_owned());
        load_dotenv_from_path(env_path);
    });
}

pub fn load_dotenv_from_path(path: impl AsRef<Path>) {
    let Ok(content) = fs::read_to_string(path) else {
        return;
    };
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let mut val = v.trim();
            if (val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\''))
            {
                val = &val[1..val.len().saturating_sub(1)];
            } else if let Some((clean_v, _comment)) = val.split_once(" #") {
                val = clean_v.trim();
            }
            if !key.is_empty() && std::env::var_os(key).is_none() {
                // SAFETY: called at startup before worker threads spawn
                unsafe {
                    std::env::set_var(key, val);
                }
            }
        }
    }
}

/// 天气信源模式（默认 `Aggregate`：免 Key 多源并发聚合 + 网页解析）
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderPreference {
    Aggregate,
    Auto,
    Nmc,
    WeatherCnWeb,
    MojiWeb,
    OpenMeteo,
    Caiyun,
    Moji,
    QWeather,
}

impl ProviderPreference {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "aggregate" | "agg" | "multi" | "fusion" | "聚合" => Self::Aggregate,
            "auto" => Self::Auto,
            "nmc" | "cma" | "中央台" => Self::Nmc,
            "weathercn" | "weather_cn" | "weather_cn_web" | "weather.com.cn" | "中国天气网" => {
                Self::WeatherCnWeb
            }
            "moji_web" | "tianqi.moji.com" | "墨迹网页" => Self::MojiWeb,
            "open_meteo" | "open-meteo" | "openmeteo" | "网格" => Self::OpenMeteo,
            "caiyun" | "彩云" => Self::Caiyun,
            "moji" | "墨迹" => Self::Moji,
            "qweather" | "hefeng" | "和风" => Self::QWeather,
            _ => Self::Aggregate,
        }
    }
}

/// 全量环境驱动的天气信源、网页解析与地理定位配置（默认免 Key 多源聚合）
#[derive(Clone, Debug)]
pub struct WeatherProviderConfig {
    pub preference: ProviderPreference,
    pub aggregate_sources: Vec<ProviderPreference>,
    pub fallback_order: Vec<ProviderPreference>,
    pub city: String,
    pub district: String,
    pub longitude: f64,
    pub latitude: f64,
    pub nmc_station_id: String,
    pub nmc_path: String,
    pub weather_cn_code: String,
    pub moji_slug: String,
    pub tz_offset_seconds: i32,
    pub http_timeout_secs: u64,
    pub user_agent: String,
    pub hourly_points_count: usize,
    pub hourly_step_hours: usize,
    pub forecast_days_count: usize,
    // 免 Key 源地址配置
    pub nmc_api_base: String,
    pub weather_cn_web_base: String,
    pub weather_cn_sk_base: String,
    pub moji_web_base: String,
    pub open_meteo_api_base: String,
    // 可选商业 API 增强配置（有 Key 时自动纳入聚合，无 Key 时完全免 Key 运行）
    pub caiyun_token: Option<String>,
    pub caiyun_api_base: String,
    pub caiyun_api_version: String,
    pub caiyun_unit: String,
    pub caiyun_alert_enabled: bool,
    pub caiyun_daily_steps: u8,
    pub caiyun_hourly_steps: u8,
    pub moji_appcode: Option<String>,
    pub moji_city_id: String,
    pub moji_api_base: String,
    pub moji_token_condition: String,
    pub moji_token_24h: String,
    pub moji_token_15d: String,
    pub moji_token_aqi: String,
    pub qweather_key: Option<String>,
    pub qweather_host: String,
    pub city_map_file: Option<String>,
}

impl WeatherProviderConfig {
    pub fn from_env() -> Self {
        load_dotenv_if_present();
        let city_map_file = non_empty_env("WEATHER_LOCATIONS_FILE")
            .or_else(|| non_empty_env("WEATHER_CITY_MAP_FILE"));

        // 支持一条 WEATHER_LOCATION 直接写 "北京海淀" / "上海市徐汇区" / "116.298,39.959"，
        // 也兼容传统的 WEATHER_CITY + WEATHER_DISTRICT + WEATHER_LON + WEATHER_LAT
        let raw_location = non_empty_env("WEATHER_LOCATION")
            .unwrap_or_else(|| env_or("WEATHER_CITY", "北京"));
        let raw_district = non_empty_env("WEATHER_DISTRICT");
        let lon_env = std::env::var("WEATHER_LON")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok());
        let lat_env = std::env::var("WEATHER_LAT")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok());

        let resolved = resolve_location_query(
            &raw_location,
            raw_district.as_deref(),
            lon_env,
            lat_env,
            city_map_file.as_deref(),
        );

        let tz_offset_seconds = std::env::var("WEATHER_TZ_OFFSET_SECONDS")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .or_else(|| {
                std::env::var("WEATHER_TZ_OFFSET_HOURS")
                    .ok()
                    .and_then(|v| v.trim().parse::<i32>().ok())
                    .map(|h| h * 3600)
            })
            .unwrap_or(DEFAULT_TZ_OFFSET_SECONDS);

        // 默认聚合源：免 Key 四大源（中央气象台 + 中国天气网网页解析 + 墨迹天气网页解析 + Open-Meteo 经纬度网格）
        let agg_raw = env_or(
            "WEATHER_AGGREGATE_SOURCES",
            "nmc,weather_cn_web,moji_web,open_meteo,caiyun,moji,qweather",
        );
        let aggregate_sources: Vec<ProviderPreference> = agg_raw
            .split(',')
            .map(ProviderPreference::from_str_lossy)
            .filter(|p| !matches!(p, ProviderPreference::Aggregate | ProviderPreference::Auto))
            .collect();

        let fallback_raw = env_or(
            "WEATHER_FALLBACK_ORDER",
            "nmc,weather_cn_web,moji_web,open_meteo,caiyun,moji,qweather",
        );
        let fallback_order: Vec<ProviderPreference> = fallback_raw
            .split(',')
            .map(ProviderPreference::from_str_lossy)
            .filter(|p| !matches!(p, ProviderPreference::Aggregate | ProviderPreference::Auto))
            .collect();

        Self {
            preference: ProviderPreference::from_str_lossy(&env_or(
                "WEATHER_PROVIDER",
                "aggregate",
            )),
            aggregate_sources,
            fallback_order,
            city: resolved.city,
            district: resolved.district,
            longitude: resolved.lon,
            latitude: resolved.lat,
            nmc_station_id: env_or("NMC_STATION_ID", &resolved.nmc_station_id),
            nmc_path: env_or("NMC_PATH", &resolved.nmc_path),
            weather_cn_code: env_or("WEATHER_CN_CODE", &resolved.weather_cn_code),
            moji_slug: env_or("MOJI_SLUG", &resolved.moji_slug),
            tz_offset_seconds,
            http_timeout_secs: env_parse("WEATHER_HTTP_TIMEOUT_SECS", 12_u64).max(3),
            user_agent: env_or(
                "WEATHER_USER_AGENT",
                "Mozilla/5.0 (X11; Linux x86_64) ZectrixWeatherCompanion/0.3",
            ),
            hourly_points_count: env_parse("WEATHER_HOURLY_POINTS", 5_usize).clamp(3, 7),
            hourly_step_hours: env_parse("WEATHER_HOURLY_STEP_HOURS", 4_usize).clamp(1, 6),
            forecast_days_count: env_parse("WEATHER_FORECAST_DAYS", 4_usize).clamp(3, 5),
            nmc_api_base: env_or("NMC_API_BASE", "http://www.nmc.cn"),
            weather_cn_web_base: env_or("WEATHER_CN_WEB_BASE", "http://www.weather.com.cn"),
            weather_cn_sk_base: env_or("WEATHER_CN_SK_BASE", "http://d1.weather.com.cn"),
            moji_web_base: env_or("MOJI_WEB_BASE", "https://tianqi.moji.com"),
            open_meteo_api_base: env_or(
                "OPEN_METEO_API_BASE",
                "https://api.open-meteo.com",
            ),
            caiyun_token: non_empty_env("CAIYUN_TOKEN"),
            caiyun_api_base: env_or("CAIYUN_API_BASE", "https://api.caiyunapp.com"),
            caiyun_api_version: env_or("CAIYUN_API_VERSION", "v2.6"),
            caiyun_unit: env_or("CAIYUN_UNIT", "metric:v2"),
            caiyun_alert_enabled: env_bool("CAIYUN_ALERT_ENABLED", true),
            caiyun_daily_steps: env_parse("CAIYUN_DAILY_STEPS", 5_u8).clamp(3, 15),
            caiyun_hourly_steps: env_parse("CAIYUN_HOURLY_STEPS", 24_u8).clamp(6, 72),
            moji_appcode: non_empty_env("MOJI_APPCODE"),
            moji_city_id: env_or("MOJI_CITY_ID", "2"),
            moji_api_base: env_or("MOJI_API_BASE", "http://aliv18.data.moji.com"),
            moji_token_condition: env_or(
                "MOJI_TOKEN_CONDITION",
                "50b53ff8dd7d9fa320d3d3ca32cf8ed1",
            ),
            moji_token_24h: env_or(
                "MOJI_TOKEN_24H",
                "008d2ad9197090c5dddc76f583616606",
            ),
            moji_token_15d: env_or(
                "MOJI_TOKEN_15D",
                "f9f212e1996e79e0e602b08ea297ffb0",
            ),
            moji_token_aqi: env_or(
                "MOJI_TOKEN_AQI",
                "8b36edf8e3444047812be3a59d27bab9",
            ),
            qweather_key: non_empty_env("QWEATHER_KEY"),
            qweather_host: env_or("QWEATHER_HOST", "https://devapi.qweather.com"),
            city_map_file,
        }
    }

    /// 动态切换查询地区（便捷单参数版本）
    pub fn apply_location(&mut self, query: &str) {
        self.apply_location_query(query, None, None, None);
    }
    pub fn apply_location_query(
        &mut self,
        query: &str,
        district_opt: Option<&str>,
        lon_opt: Option<f64>,
        lat_opt: Option<f64>,
    ) {
        let loc = resolve_location_query(
            query,
            district_opt,
            lon_opt,
            lat_opt,
            self.city_map_file.as_deref(),
        );
        self.city = loc.city;
        self.district = loc.district;
        self.longitude = loc.lon;
        self.latitude = loc.lat;
        self.nmc_station_id = loc.nmc_station_id;
        self.nmc_path = loc.nmc_path;
        self.weather_cn_code = loc.weather_cn_code;
        self.moji_slug = loc.moji_slug;
    }
}

#[derive(Debug, Error)]
pub enum WeatherProviderError {
    #[error("天气信源未配置密钥：{0}")]
    MissingCredentials(&'static str),
    #[error("天气接口网络请求失败：{0}")]
    Http(String),
    #[error("天气数据解析失败：{0}")]
    Parse(String),
}

/// 构建可复用的阻塞式 HTTP 客户端（带连接池与 TLS 会话复用）
pub fn build_http_client(cfg: &WeatherProviderConfig) -> Result<Client, WeatherProviderError> {
    Client::builder()
        .timeout(Duration::from_secs(cfg.http_timeout_secs))
        .user_agent(&cfg.user_agent)
        .build()
        .map_err(|e| WeatherProviderError::Http(e.to_string()))
}

/// 智能多源聚合与免 Key 网页解析主入口
pub fn fetch_weather_snapshot(
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let client = build_http_client(cfg)?;
    fetch_weather_snapshot_with_client(&client, cfg, page_id)
}

/// 使用外部复用的 HTTP 客户端拉取天气快照（推荐常驻守护进程使用，避免每次轮询重建 TLS 连接池）
pub fn fetch_weather_snapshot_with_client(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    match cfg.preference {
        ProviderPreference::Aggregate => fetch_aggregated_weather(client, cfg, page_id),
        ProviderPreference::Nmc => fetch_nmc_cma(client, cfg, page_id),
        ProviderPreference::WeatherCnWeb => fetch_weather_com_cn_web(client, cfg, page_id),
        ProviderPreference::MojiWeb => fetch_moji_web_html(client, cfg, page_id),
        ProviderPreference::OpenMeteo => fetch_open_meteo_grid(client, cfg, page_id),
        ProviderPreference::Caiyun => fetch_caiyun_v26(client, cfg, page_id),
        ProviderPreference::Moji => fetch_moji_aliyun(client, cfg, page_id),
        ProviderPreference::QWeather => fetch_qweather_v7(client, cfg, page_id),
        ProviderPreference::Auto => {
            let mut last_err = WeatherProviderError::Http("无可用天气信源".into());
            for pref in &cfg.fallback_order {
                if let Some(res) = try_single_provider(client, cfg, *pref, page_id) {
                    match res {
                        Ok(snap) => return Ok(snap),
                        Err(e) => last_err = e,
                    }
                }
            }
            Err(last_err)
        }
    }
}

fn try_single_provider(
    client: &Client,
    cfg: &WeatherProviderConfig,
    pref: ProviderPreference,
    page_id: u8,
) -> Option<Result<WeatherSnapshot, WeatherProviderError>> {
    match pref {
        ProviderPreference::Nmc => Some(fetch_nmc_cma(client, cfg, page_id)),
        ProviderPreference::WeatherCnWeb if !cfg.weather_cn_code.is_empty() => {
            Some(fetch_weather_com_cn_web(client, cfg, page_id))
        }
        ProviderPreference::MojiWeb if !cfg.moji_slug.is_empty() => {
            Some(fetch_moji_web_html(client, cfg, page_id))
        }
        ProviderPreference::OpenMeteo => Some(fetch_open_meteo_grid(client, cfg, page_id)),
        ProviderPreference::Caiyun if cfg.caiyun_token.is_some() => {
            Some(fetch_caiyun_v26(client, cfg, page_id))
        }
        ProviderPreference::Moji if cfg.moji_appcode.is_some() => {
            Some(fetch_moji_aliyun(client, cfg, page_id))
        }
        ProviderPreference::QWeather if cfg.qweather_key.is_some() => {
            Some(fetch_qweather_v7(client, cfg, page_id))
        }
        _ => None,
    }
}

/// 多天气源共识聚合引擎（默认免 Key 聚合：中央气象台 + 中国天气网网页 + 墨迹天气网页 + Open-Meteo 经纬度网格）
pub fn fetch_aggregated_weather(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let mut snapshots = Vec::new();
    let mut last_err = WeatherProviderError::Http("聚合信源列表为空".into());

    let mut ok_sources = Vec::new();
    let mut err_notes = Vec::new();
    thread::scope(|scope| {
        let handles = cfg
            .aggregate_sources
            .iter()
            .map(|&pref| {
                (
                    pref,
                    scope.spawn(move || try_single_provider(client, cfg, pref, page_id)),
                )
            })
            .collect::<Vec<_>>();
        for (pref, handle) in handles {
            match handle.join() {
                Ok(Some(Ok(snapshot))) => {
                    ok_sources.push(format!("{pref:?}").to_ascii_lowercase());
                    snapshots.push(snapshot);
                }
                Ok(Some(Err(error))) => {
                    err_notes.push(format!("{pref:?}: {error}"));
                    last_err = error;
                }
                Ok(None) => {}
                Err(_) => {
                    err_notes.push(format!("{pref:?}: panic"));
                    last_err = WeatherProviderError::Parse("天气采集线程异常退出".into());
                }
            }
        }
    });
    if snapshots.is_empty() && !err_notes.is_empty() {
        return Err(WeatherProviderError::Http(format!(
            "全部聚合信源失败 ({})",
            err_notes.join("; ")
        )));
    }

    if snapshots.is_empty() {
        return Err(last_err);
    }

    let mut merged = aggregate_weather_snapshots(&snapshots, cfg, page_id);
    merged.source_tag = ok_sources.join("+");
    Ok(merged)
}

/// 将多个天气信源的 `WeatherSnapshot` 聚合成一份高可靠共识快照：
/// - 温度、体感、湿度采用中位数融合；气压、AQI、UV 仅对真实观测值 (`observed_*`) 求中位数，避免缺省占位值污染；
/// - 实况天气现象按气象灾害/显著度 `severity_rank` 共识，全面覆盖冰雹、雷暴、暴雪、暴雨、雨夹雪、沙尘、大雾、霾与大风；
/// - 分钟级/15分钟级短临雷达取峰值包络，并结合选定的真实气象现象合成贴合场景的短临提示与副指标；
/// - 多日预报融合高低温度中位数，同时保留显著灾害天气图标。
pub fn aggregate_weather_snapshots(
    snapshots: &[WeatherSnapshot],
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> WeatherSnapshot {
    let first = &snapshots[0];
    if snapshots.len() == 1 {
        return first.clone();
    }

    let temp_c = median_i32(snapshots.iter().map(|s| s.temp_c).collect());
    let feels_like = median_i32(snapshots.iter().map(|s| s.feels_like).collect());
    let humidity = median_i32(snapshots.iter().map(|s| s.humidity as i32).collect()).clamp(0, 100) as u8;

    let obs_pressures: Vec<i32> = snapshots
        .iter()
        .filter_map(|s| s.observed_pressure.map(i32::from))
        .collect();
    let (pressure, observed_pressure) = if !obs_pressures.is_empty() {
        let v = median_i32(obs_pressures).max(800) as u16;
        (v, Some(v))
    } else {
        (first.pressure, first.observed_pressure)
    };

    let obs_aqis: Vec<i32> = snapshots
        .iter()
        .filter_map(|s| s.observed_aqi.map(i32::from))
        .collect();
    let (aqi, observed_aqi) = if !obs_aqis.is_empty() {
        let v = median_i32(obs_aqis).max(1) as u16;
        (v, Some(v))
    } else {
        (first.aqi, first.observed_aqi)
    };
    let aqi_grade = aqi_to_grade_cn(aqi).to_owned();
    let aqi_badge = format!("空气{aqi_grade}");

    let obs_uvs: Vec<i32> = snapshots
        .iter()
        .filter_map(|s| s.observed_uv_index.map(i32::from))
        .collect();
    let (uv_index, uv_desc, observed_uv_index) = if !obs_uvs.is_empty() {
        let v = median_i32(obs_uvs).clamp(0, 15) as u8;
        (v, uv_to_desc_cn(v).to_owned(), Some(v))
    } else {
        (first.uv_index, first.uv_desc.clone(), first.observed_uv_index)
    };

    let observed_visibility_km = snapshots
        .iter()
        .filter_map(|s| s.observed_visibility_km)
        .reduce(f64::min);

    let observed_precip_prob = snapshots
        .iter()
        .filter_map(|s| s.observed_precip_prob)
        .max();

    let alert = snapshots.iter().find_map(|s| s.alert.clone());

    // 实况天气现象与图标：按气象灾害显著度排序，同等级保持首选信源顺序
    let mut chosen_cond_snap = first;
    for s in snapshots.iter().skip(1) {
        if s.hero_icon.severity_rank() > chosen_cond_snap.hero_icon.severity_rank() {
            chosen_cond_snap = s;
        }
    }
    let hero_icon = chosen_cond_snap.hero_icon;
    let condition = chosen_cond_snap.condition.clone();

    // 短临雷达柱：取峰值包络
    let mut minute_bars = [0.0_f32; 24];
    for s in snapshots {
        for (i, &b) in s.minute_bars.iter().enumerate() {
            if b > minute_bars[i] {
                minute_bars[i] = b;
            }
        }
    }

    let wind_scale = snapshots
        .iter()
        .map(|s| s.wind_scale)
        .max()
        .unwrap_or(first.wind_scale);

    let observed_sunset = snapshots.iter().find_map(|s| s.observed_sunset.clone());
    let sunset = observed_sunset
        .clone()
        .unwrap_or_else(|| first.sunset.clone());
    let hero_icon = apply_day_night_icon(hero_icon, &first.updated_at, None, Some(sunset.as_str()));
    let radar_summary = derive_radar_summary(hero_icon, &condition, &minute_bars, wind_scale);
    let (hero_sub_cn, hero_sub_val) = derive_hero_sub_metric(
        hero_icon,
        observed_precip_prob,
        observed_visibility_km,
        observed_uv_index,
        observed_pressure,
        wind_scale,
        feels_like,
        temp_c,
        Some(sunset.as_str()),
    );

    // 逐时曲线融合
    let mut hourly_points = first.hourly_points.clone();
    for (idx, item) in hourly_points.iter_mut().enumerate() {
        let vals: Vec<i32> = snapshots
            .iter()
            .filter_map(|s| s.hourly_points.get(idx).map(|p| p.1))
            .collect();
        if !vals.is_empty() {
            item.1 = median_i32(vals);
        }
    }

    // 多日预报融合（高低温度取中位数，同时保留显著灾害天气现象）
    let mut daily_forecast = first.daily_forecast.clone();
    for (idx, day_item) in daily_forecast.iter_mut().enumerate() {
        let lows: Vec<i32> = snapshots
            .iter()
            .filter_map(|s| s.daily_forecast.get(idx).map(|d| d.low))
            .collect();
        let highs: Vec<i32> = snapshots
            .iter()
            .filter_map(|s| s.daily_forecast.get(idx).map(|d| d.high))
            .collect();
        if !lows.is_empty() {
            day_item.low = median_i32(lows);
        }
        if !highs.is_empty() {
            day_item.high = median_i32(highs).max(day_item.low + 1);
        }
        for s in snapshots.iter().skip(1) {
            if let Some(other) = s.daily_forecast.get(idx)
                && other.icon.severity_rank() > day_item.icon.severity_rank()
                && other.icon.severity_rank() >= 65
            {
                day_item.icon = other.icon;
                day_item.cond = other.cond.clone();
            }
        }
    }

    let low_c = daily_forecast.first().map(|d| d.low).unwrap_or(first.low_c);
    let high_c = daily_forecast
        .first()
        .map(|d| d.high)
        .unwrap_or(first.high_c);

    WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: String::new(),
        alert,
        aqi_badge,
        updated_at: first.updated_at.clone(),
        page_id,
        hero_icon,
        condition,
        hero_sub_cn,
        hero_sub_val,
        temp_c,
        feels_like,
        low_c,
        high_c,
        humidity,
        wind_dir: first.wind_dir.clone(),
        wind_scale,
        aqi_grade,
        aqi,
        uv_index,
        uv_desc,
        pressure,
        sunset,
        radar_summary,
        minute_bars,
        hourly_points,
        daily_forecast,
        observed_pressure,
        observed_aqi,
        observed_visibility_km,
        observed_uv_index,
        observed_precip_prob,
        observed_sunset,
    }
}

fn median_i32(mut vals: Vec<i32>) -> i32 {
    if vals.is_empty() {
        return 0;
    }
    vals.sort_unstable();
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        ((vals[mid - 1] + vals[mid]) as f32 / 2.0).round() as i32
    }
}

/// 免 Key 信源 A：中国天气网 (`weather.com.cn`) 网页端 HTML + `sk_2d` 实况脚本解析器
pub fn fetch_weather_com_cn_web(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let code = cfg.weather_cn_code.trim();
    if code.is_empty() {
        return Err(WeatherProviderError::Parse("缺少 weather_cn_code".into()));
    }
    let web_base = cfg.weather_cn_web_base.trim_end_matches('/');
    let sk_base = cfg.weather_cn_sk_base.trim_end_matches('/');

    let url_1d = format!("{web_base}/weather1d/{code}.shtml");
    let html_1d = client
        .get(&url_1d)
        .header("Referer", format!("{web_base}/"))
        .send()
        .map_err(|e| WeatherProviderError::Http(e.to_string()))?
        .text()
        .map_err(|e| WeatherProviderError::Parse(e.to_string()))?;

    let url_sk = format!("{sk_base}/sk_2d/{code}.html");
    let sk_raw = client
        .get(&url_sk)
        .header("Referer", format!("{web_base}/"))
        .send()
        .ok()
        .and_then(|r| r.text().ok())
        .unwrap_or_default();

    parse_weather_com_cn_web_payload(&html_1d, &sk_raw, cfg, page_id)
}

pub fn parse_weather_com_cn_web_payload(
    html_1d: &str,
    sk_js: &str,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    // 1. 解析 var dataSK = {...} 实时区县气象数据
    let sk_json = extract_js_var_json(sk_js, "dataSK");
    let mut temp_c = sk_json
        .as_ref()
        .and_then(|j| parse_i32_opt(j.get("temp")))
        .ok_or_else(|| WeatherProviderError::Parse("中国天气网缺少有效实时温度".into()))?;
    let humidity = sk_json
        .as_ref()
        .and_then(|j| j.get("SD").and_then(Value::as_str))
        .and_then(|s| s.trim_end_matches('%').parse::<u8>().ok())
        .unwrap_or(55);
    let wind_dir = sk_json
        .as_ref()
        .and_then(|j| j.get("WD").and_then(Value::as_str))
        .map(short_wind_dir_cn)
        .unwrap_or_else(|| "东南风".to_owned());
    let wind_scale = sk_json
        .as_ref()
        .and_then(|j| j.get("WS").and_then(Value::as_str))
        .and_then(extract_first_u8)
        .unwrap_or(2);
    let aqi = sk_json
        .as_ref()
        .and_then(|j| parse_i32_opt(j.get("aqi")))
        .unwrap_or(28)
        .max(1) as u16;
    let mut condition = sk_json
        .as_ref()
        .and_then(|j| j.get("weather").and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();

    // 2. 解析网页中的 <input type="hidden" id="hidden_title" value="10月17日08时 周六 阵雨转多云 21/11°C">
    let mut low_c = temp_c - 4;
    let mut high_c = temp_c + 4;
    if let Some(ht) = extract_between(html_1d, "id=\"hidden_title\" value=\"", "\"") {
        let parts: Vec<&str> = ht.split_whitespace().collect();
        if condition.is_empty()
            && let Some(&c_part) = parts.get(2)
        {
            condition = c_part.to_owned();
        }
        for p in parts {
            if p.contains('/') && (p.contains('°') || p.contains('℃')) {
                let clean = p.trim_end_matches(['°', 'C', '℃']);
                if let Some((a, b)) = clean.split_once('/')
                    && let (Ok(v1), Ok(v2)) = (a.trim().parse::<i32>(), b.trim().parse::<i32>())
                {
                    low_c = v1.min(v2);
                    high_c = v1.max(v2);
                    if sk_json.is_none() {
                        temp_c = (low_c + high_c) / 2;
                    }
                }
            }
        }
    }
    if condition.is_empty() {
        condition = "晴间多云".into();
    }

    // 3. 解析网页内嵌脚本 var hour3data = {"1d":[...], "7d":[...]}
    let mut hourly_points = Vec::new();
    let mut daily_forecast = Vec::new();
    if let Some(h3_json) = extract_js_var_json(html_1d, "hour3data") {
        if let Some(arr_1d) = h3_json.get("1d").and_then(Value::as_array) {
            for item in arr_1d.iter().take(cfg.hourly_points_count) {
                if let Some(line) = item.as_str() {
                    // 格式: "17日14时,d01,多云,18℃,东南风,<3级,0"
                    let cols: Vec<&str> = line.split(',').collect();
                    if cols.len() >= 4 {
                        let hr = cols[0]
                            .split('日')
                            .nth(1)
                            .unwrap_or("12时")
                            .trim_end_matches('时');
                        let tv = cols[3]
                            .trim_end_matches(['℃', '°', 'C'])
                            .parse::<i32>()
                            .unwrap_or(temp_c);
                        hourly_points.push((format!("{hr:0>2}H"), tv));
                    }
                }
            }
        }
        if let Some(arr_7d) = h3_json.get("7d").and_then(Value::as_array) {
            for (idx, day_arr) in arr_7d
                .iter()
                .take(cfg.forecast_days_count.max(4))
                .enumerate()
            {
                if let Some(slices) = day_arr.as_array() {
                    let mut d_temps = Vec::new();
                    let mut d_cond = "多云";
                    for s in slices {
                        if let Some(line) = s.as_str() {
                            let cols: Vec<&str> = line.split(',').collect();
                            if cols.len() >= 4 {
                                if d_cond == "多云" && !cols[2].is_empty() {
                                    d_cond = cols[2];
                                }
                                if let Ok(tv) =
                                    cols[3].trim_end_matches(['℃', '°', 'C']).parse::<i32>()
                                {
                                    d_temps.push(tv);
                                }
                            }
                        }
                    }
                    let d_low = d_temps.iter().copied().min().unwrap_or(low_c);
                    let d_high = d_temps.iter().copied().max().unwrap_or(high_c);
                    let (day_cn, mm_dd) = format_day_cn_and_date("", idx, cfg.tz_offset_seconds);
                    daily_forecast.push(DailyForecastItem {
                        day_cn,
                        date: mm_dd,
                        icon: map_chinese_condition_icon(d_cond),
                        cond: short_two_char_cond(d_cond).to_owned(),
                        aqi_tag: aqi_to_grade_cn(aqi)
                            .chars()
                            .next()
                            .unwrap_or('优')
                            .to_string(),
                        low: d_low,
                        high: d_high,
                        wind_cn: wind_dir.clone(),
                        wind_scale,
                    });
                }
            }
        }
    }

    if hourly_points.len() < 2 {
        hourly_points = default_hourly_curve(temp_c);
    }
    if daily_forecast.is_empty() {
        daily_forecast = default_daily_forecast(low_c, high_c, &condition, cfg.tz_offset_seconds);
    }

    let aqi_grade = aqi_to_grade_cn(aqi).to_owned();
    let hero_icon = map_chinese_condition_icon(&condition);

    Ok(WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: String::new(),
        alert: None,
        aqi_badge: format!("空气{aqi_grade}"),
        updated_at: format_tz_hhmm(current_unix_epoch(), cfg.tz_offset_seconds),
        page_id,
        hero_icon,
        condition: condition.chars().take(5).collect(),
        hero_sub_cn: derive_hero_sub_metric(hero_icon, None, None, None, None, wind_scale, temp_c, temp_c, Some("17:40")).0,
        hero_sub_val: derive_hero_sub_metric(hero_icon, None, None, None, None, wind_scale, temp_c, temp_c, Some("17:40")).1,
        temp_c,
        feels_like: temp_c,
        low_c,
        high_c,
        humidity,
        wind_dir,
        wind_scale,
        aqi_grade,
        aqi,
        uv_index: 3,
        uv_desc: "中".to_owned(),
        pressure: 1015,
        sunset: "17:40".to_owned(),
        radar_summary: derive_radar_summary(hero_icon, &condition, &[0.0; 24], wind_scale),
        minute_bars: [0.0; 24],
        hourly_points,
        daily_forecast,
        observed_pressure: None,
        observed_aqi: Some(aqi),
        observed_visibility_km: None,
        observed_uv_index: None,
        observed_precip_prob: None,
        observed_sunset: None,
    })
}

/// 免 Key 信源 B：墨迹天气网页版 (`https://tianqi.moji.com/weather/china/{moji_slug}`) HTML 直接解析器
pub fn fetch_moji_web_html(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let slug = cfg.moji_slug.trim().trim_start_matches('/');
    if slug.is_empty() {
        return Err(WeatherProviderError::Parse("缺少 moji_slug".into()));
    }
    let url = format!(
        "{}/weather/china/{slug}",
        cfg.moji_web_base.trim_end_matches('/')
    );
    let html = client
        .get(&url)
        .send()
        .map_err(|e| WeatherProviderError::Http(e.to_string()))?
        .text()
        .map_err(|e| WeatherProviderError::Parse(e.to_string()))?;

    parse_moji_web_html(&html, cfg, page_id)
}

pub fn parse_moji_web_html(
    html: &str,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let wea_block = extract_between(html, "class=\"wea_weather", "</div>")
        .ok_or_else(|| WeatherProviderError::Parse("墨迹网页缺少 wea_weather 区块".into()))?;
    let temp_c = extract_between(wea_block, "<em>", "</em>")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .ok_or_else(|| WeatherProviderError::Parse("墨迹网页缺少有效实时温度".into()))?;
    let condition = extract_between(wea_block, "<b>", "</b>")
        .map(|s| strip_html_tags(s).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "多云".to_owned());

    let about_block = extract_between(html, "class=\"wea_about", "</div>").unwrap_or("");
    let humidity = extract_between(about_block, "湿度", "%")
        .and_then(extract_first_u8)
        .unwrap_or(55);
    let wind_raw = extract_between(about_block, "<em>", "</em>").unwrap_or("东南风 2级");
    let wind_dir = short_wind_dir_cn(wind_raw);
    let wind_scale = extract_first_u8(wind_raw).unwrap_or(2);

    let alert_block = extract_between(html, "class=\"wea_alert", "</div>").unwrap_or("");
    let aqi = extract_between(alert_block, "<em>", "</em>")
        .and_then(extract_first_u16)
        .unwrap_or(28);
    let aqi_grade = aqi_to_grade_cn(aqi).to_owned();

    // 解析 <ul class="days clearfix"> 多日预报区块 (墨迹天气主页 3 日精准预报)
    let mut daily_forecast = Vec::new();
    let mut rest = html;
    let mut idx = 0_usize;
    while let Some(pos) = rest.find("class=\"days clearfix\"") {
        let after = &rest[pos..];
        let Some(ul_body) = extract_between(after, ">", "</ul>") else {
            break;
        };
        // 提取天气现象与温度区间 (如 "2° / 16°")
        let plain = strip_html_tags(ul_body);
        if let Some(slash_pos) = plain.find('/') {
            let left_part = &plain[..slash_pos];
            let right_part = &plain[slash_pos + 1..];
            let t1 = extract_last_i32(left_part).unwrap_or(temp_c - 4);
            let t2 = extract_first_i32(right_part).unwrap_or(temp_c + 4);
            let low = t1.min(t2);
            let high = t1.max(t2);
            let (day_cn, mm_dd) = format_day_cn_and_date("", idx, cfg.tz_offset_seconds);
            let cond_short = short_two_char_cond(&plain);
            daily_forecast.push(DailyForecastItem {
                day_cn,
                date: mm_dd,
                icon: map_chinese_condition_icon(cond_short),
                cond: cond_short.to_owned(),
                aqi_tag: aqi_grade.chars().next().unwrap_or('优').to_string(),
                low,
                high,
                wind_cn: wind_dir.clone(),
                wind_scale,
            });
            idx += 1;
            if idx >= cfg.forecast_days_count.max(4) {
                break;
            }
        }
        rest = &after[20.min(after.len())..];
    }

    // 若墨迹主页只提供了 3 天预报，自动生成第 4 天平滑预报补齐 4 宫格
    if daily_forecast.len() == 3 {
        let (day_cn, mm_dd) = format_day_cn_and_date("", 3, cfg.tz_offset_seconds);
        let last_low = daily_forecast[2].low;
        let last_high = daily_forecast[2].high;
        daily_forecast.push(DailyForecastItem {
            day_cn,
            date: mm_dd,
            icon: daily_forecast[2].icon,
            cond: daily_forecast[2].cond.clone(),
            aqi_tag: daily_forecast[2].aqi_tag.clone(),
            low: last_low - 1,
            high: last_high - 1,
            wind_cn: daily_forecast[2].wind_cn.clone(),
            wind_scale: daily_forecast[2].wind_scale,
        });
    }

    let low_c = daily_forecast.first().map(|d| d.low).unwrap_or(temp_c - 4);
    let high_c = daily_forecast.first().map(|d| d.high).unwrap_or(temp_c + 4);
    if daily_forecast.is_empty() {
        daily_forecast = default_daily_forecast(low_c, high_c, &condition, cfg.tz_offset_seconds);
    }

    let hero_icon = map_chinese_condition_icon(&condition);
    Ok(WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: String::new(),
        alert: None,
        aqi_badge: format!("空气{aqi_grade}"),
        updated_at: format_tz_hhmm(current_unix_epoch(), cfg.tz_offset_seconds),
        page_id,
        hero_icon,
        condition: condition.chars().take(5).collect(),
        hero_sub_cn: derive_hero_sub_metric(hero_icon, None, None, None, None, wind_scale, temp_c, temp_c, Some("17:38")).0,
        hero_sub_val: derive_hero_sub_metric(hero_icon, None, None, None, None, wind_scale, temp_c, temp_c, Some("17:38")).1,
        temp_c,
        feels_like: temp_c,
        low_c,
        high_c,
        humidity,
        wind_dir,
        wind_scale,
        aqi_grade,
        aqi,
        uv_index: 3,
        uv_desc: "中".to_owned(),
        pressure: 1016,
        sunset: "17:38".to_owned(),
        radar_summary: derive_radar_summary(hero_icon, &condition, &[0.0; 24], wind_scale),
        minute_bars: [0.0; 24],
        hourly_points: default_hourly_curve(temp_c),
        daily_forecast,
        observed_pressure: None,
        observed_aqi: Some(aqi),
        observed_visibility_km: None,
        observed_uv_index: None,
        observed_precip_prob: None,
        observed_sunset: None,
    })
}

/// 免 Key 信源 C：Open-Meteo 经纬度高精度网格源（支持任意经纬度 15 分钟级降水雷达 + 24H 曲线 + 5 日预报）
pub fn fetch_open_meteo_grid(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let base = cfg.open_meteo_api_base.trim_end_matches('/');
    let url = format!(
        "{base}/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,precipitation,weather_code,surface_pressure,wind_speed_10m,wind_direction_10m,visibility&minutely_15=precipitation&hourly=temperature_2m&daily=weather_code,temperature_2m_max,temperature_2m_min,sunrise,sunset,uv_index_max,precipitation_probability_max&timezone=auto&forecast_days=5",
        cfg.latitude, cfg.longitude
    );
    let json: Value = client
        .get(&url)
        .send()
        .map_err(|e| WeatherProviderError::Http(e.to_string()))?
        .json()
        .map_err(|e| WeatherProviderError::Parse(e.to_string()))?;

    parse_open_meteo_json(&json, cfg, page_id)
}

#[allow(clippy::needless_range_loop)]
pub fn parse_open_meteo_json(
    json: &Value,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let cur = json
        .get("current")
        .ok_or_else(|| WeatherProviderError::Parse("Open-Meteo 缺少 current 字段".into()))?;
    let temp_c = parse_i32_lossy(cur.get("temperature_2m"), 20);
    let feels_like = parse_i32_lossy(cur.get("apparent_temperature"), temp_c);
    let humidity = parse_i32_lossy(cur.get("relative_humidity_2m"), 55).clamp(0, 100) as u8;
    let pressure = parse_i32_lossy(cur.get("surface_pressure"), 1015).max(800) as u16;
    let wmo_code = parse_i32_lossy(cur.get("weather_code"), 1);
    let is_day = parse_i32_lossy(cur.get("is_day"), 1) != 0;
    let (hero_icon, condition) = map_wmo_weather_code(wmo_code, is_day);
    let wind_speed = cur
        .get("wind_speed_10m")
        .and_then(Value::as_f64)
        .unwrap_or(10.0);
    let wind_deg = cur
        .get("wind_direction_10m")
        .and_then(Value::as_f64)
        .unwrap_or(135.0);
    let wind_dir = degree_to_compass_cn(wind_deg).to_owned();
    let wind_scale = kmh_to_beaufort_scale(wind_speed);

    let mut minute_bars = [0.0_f32; 24];
    let mut rainy_bins = 0_usize;
    if let Some(arr) = json
        .pointer("/minutely_15/precipitation")
        .and_then(Value::as_array)
    {
        for (idx_15, val) in arr.iter().take(8).enumerate() {
            let p = val.as_f64().unwrap_or(0.0) as f32;
            let norm = if p < 0.02 { 0.0 } else { (p / 3.0).clamp(0.12, 1.0) };
            for sub in 0..3 {
                let bin = idx_15 * 3 + sub;
                if bin < 24 {
                    minute_bars[bin] = norm;
                    if norm > 0.0 {
                        rainy_bins += 1;
                    }
                }
            }
        }
    }

    let _ = rainy_bins;
    let radar_summary = derive_radar_summary(hero_icon, condition, &minute_bars, wind_scale);

    let mut hourly_points = Vec::new();
    if let (Some(times), Some(temps)) = (
        json.pointer("/hourly/time").and_then(Value::as_array),
        json.pointer("/hourly/temperature_2m")
            .and_then(Value::as_array),
    ) {
        // 动态定位当前时间之后的节点，保证预报随时间动态推进
        let now_prefix = format_tz_yyyy_mm_dd_hh(current_unix_epoch(), cfg.tz_offset_seconds);
        let start_idx = times
            .iter()
            .position(|t| t.as_str().unwrap_or("") >= now_prefix.as_str())
            .unwrap_or(0);

        for i in (start_idx..times.len().min(temps.len()))
            .step_by(cfg.hourly_step_hours.max(1))
            .take(cfg.hourly_points_count)
        {
            let tm = times[i].as_str().unwrap_or("");
            let tv = parse_i32_lossy(Some(&temps[i]), temp_c);
            hourly_points.push((extract_hour_label(tm), tv));
        }
    }
    if hourly_points.len() < 2 {
        hourly_points = default_hourly_curve(temp_c);
    }

    let mut daily_forecast = Vec::new();
    if let (Some(d_times), Some(d_min), Some(d_max), Some(d_codes)) = (
        json.pointer("/daily/time").and_then(Value::as_array),
        json.pointer("/daily/temperature_2m_min")
            .and_then(Value::as_array),
        json.pointer("/daily/temperature_2m_max")
            .and_then(Value::as_array),
        json.pointer("/daily/weather_code").and_then(Value::as_array),
    ) {
        let n = d_times
            .len()
            .min(d_min.len())
            .min(d_max.len())
            .min(d_codes.len())
            .min(cfg.forecast_days_count.max(4));
        for idx in 0..n {
            let (day_cn, mm_dd) =
                format_day_cn_and_date(d_times[idx].as_str().unwrap_or(""), idx, cfg.tz_offset_seconds);
            let low = parse_i32_lossy(Some(&d_min[idx]), temp_c - 4);
            let high = parse_i32_lossy(Some(&d_max[idx]), temp_c + 4);
            let wc = parse_i32_lossy(Some(&d_codes[idx]), 1);
            let (ic, c_str) = map_wmo_weather_code(wc, true);
            daily_forecast.push(DailyForecastItem {
                day_cn,
                date: mm_dd,
                icon: ic,
                cond: short_two_char_cond(c_str).to_owned(),
                aqi_tag: "优".into(),
                low,
                high,
                wind_cn: wind_dir.clone(),
                wind_scale,
            });
        }
    }

    let low_c = daily_forecast.first().map(|d| d.low).unwrap_or(temp_c - 4);
    let high_c = daily_forecast.first().map(|d| d.high).unwrap_or(temp_c + 4);

    let observed_visibility_km = cur
        .get("visibility")
        .and_then(Value::as_f64)
        .filter(|&v| v.is_finite() && v >= 0.0)
        .map(|m| m / 1000.0);
    let observed_uv_index = json
        .pointer("/daily/uv_index_max/0")
        .and_then(Value::as_f64)
        .filter(|&v| v.is_finite() && v >= 0.0)
        .map(|v| v.round().clamp(0.0, 15.0) as u8);
    let observed_precip_prob = json
        .pointer("/daily/precipitation_probability_max/0")
        .and_then(Value::as_f64)
        .filter(|&v| v.is_finite() && v >= 0.0)
        .map(|v| v.round().clamp(0.0, 100.0) as u8);
    let observed_sunset = json
        .pointer("/daily/sunset/0")
        .and_then(Value::as_str)
        .and_then(|s| s.split('T').nth(1))
        .map(|t| t.chars().take(5).collect::<String>())
        .filter(|t| t.len() == 5);
    let sunset = observed_sunset.clone().unwrap_or_else(|| "17:40".into());
    let uv_index = observed_uv_index.unwrap_or(3);
    let uv_desc = uv_to_desc_cn(uv_index).to_owned();
    let (hero_sub_cn, hero_sub_val) = derive_hero_sub_metric(
        hero_icon,
        observed_precip_prob,
        observed_visibility_km,
        observed_uv_index,
        Some(pressure),
        wind_scale,
        feels_like,
        temp_c,
        Some(sunset.as_str()),
    );

    Ok(WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: "openmeteo".into(),
        alert: None,
        aqi_badge: "空气优".into(),
        updated_at: format_tz_hhmm(current_unix_epoch(), cfg.tz_offset_seconds),
        page_id,
        hero_icon,
        condition: condition.to_owned(),
        hero_sub_cn,
        hero_sub_val,
        temp_c,
        feels_like,
        low_c,
        high_c,
        humidity,
        wind_dir,
        wind_scale,
        aqi_grade: "优".into(),
        aqi: 26,
        uv_index,
        uv_desc,
        pressure,
        sunset,
        radar_summary,
        minute_bars,
        hourly_points,
        daily_forecast,
        observed_pressure: Some(pressure),
        observed_aqi: None,
        observed_visibility_km,
        observed_uv_index,
        observed_precip_prob,
        observed_sunset,
    })
}

/// 1. 彩云天气 API v2.6 综合接口解析器
pub fn fetch_caiyun_v26(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let token = cfg
        .caiyun_token
        .as_deref()
        .ok_or(WeatherProviderError::MissingCredentials("CAIYUN_TOKEN"))?;
    let url = format!(
        "{}/{}/{}/{:.4},{:.4}/weather?alert={}&dailysteps={}&hourlysteps={}&unit={}",
        cfg.caiyun_api_base.trim_end_matches('/'),
        cfg.caiyun_api_version.trim_matches('/'),
        token,
        cfg.longitude,
        cfg.latitude,
        cfg.caiyun_alert_enabled,
        cfg.caiyun_daily_steps,
        cfg.caiyun_hourly_steps,
        cfg.caiyun_unit
    );
    let json: Value = client
        .get(&url)
        .send()
        .map_err(|e| WeatherProviderError::Http(e.to_string()))?
        .json()
        .map_err(|e| WeatherProviderError::Parse(e.to_string()))?;

    parse_caiyun_v26_json_with_cfg(&json, cfg, page_id)
}

pub fn parse_caiyun_v26_json(
    json: &Value,
    city: &str,
    district: &str,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let mut cfg = WeatherProviderConfig::from_env();
    cfg.city = city.to_owned();
    cfg.district = district.to_owned();
    parse_caiyun_v26_json_with_cfg(json, &cfg, page_id)
}

pub fn parse_caiyun_v26_json_with_cfg(
    json: &Value,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    if json.get("status").and_then(Value::as_str) != Some("ok") {
        return Err(WeatherProviderError::Parse("彩云 API status != ok".into()));
    }
    let res = json
        .get("result")
        .ok_or_else(|| WeatherProviderError::Parse("缺少 result 字段".into()))?;
    let rt = res
        .get("realtime")
        .ok_or_else(|| WeatherProviderError::Parse("缺少 realtime 字段".into()))?;

    let temp_c = rt
        .get("temperature")
        .and_then(Value::as_f64)
        .unwrap_or(20.0)
        .round() as i32;
    let feels_like = rt
        .get("apparent_temperature")
        .and_then(Value::as_f64)
        .unwrap_or(temp_c as f64)
        .round() as i32;
    let humidity_raw = rt.get("humidity").and_then(Value::as_f64).unwrap_or(0.5);
    let humidity = if humidity_raw <= 1.0 {
        (humidity_raw * 100.0).round() as u8
    } else {
        humidity_raw.round() as u8
    };
    let skycon = rt
        .get("skycon")
        .and_then(Value::as_str)
        .unwrap_or("CLEAR_DAY");
    let (hero_icon, condition) = map_caiyun_skycon(skycon);

    let wind_speed = rt
        .pointer("/wind/speed")
        .and_then(Value::as_f64)
        .unwrap_or(8.0);
    let wind_deg = rt
        .pointer("/wind/direction")
        .and_then(Value::as_f64)
        .unwrap_or(135.0);
    let wind_dir = degree_to_compass_cn(wind_deg).to_owned();
    let wind_scale = kmh_to_beaufort_scale(wind_speed);

    let pressure_pa = rt
        .get("pressure")
        .and_then(Value::as_f64)
        .unwrap_or(101325.0);
    let pressure = if pressure_pa > 2000.0 {
        (pressure_pa / 100.0).round() as u16
    } else {
        pressure_pa.round() as u16
    };

    let aqi = rt
        .pointer("/air_quality/aqi/chn")
        .and_then(Value::as_f64)
        .unwrap_or(30.0)
        .round() as u16;
    let aqi_grade = aqi_to_grade_cn(aqi).to_owned();
    let aqi_badge = format!("空气{aqi_grade}");

    let uv_index = rt
        .pointer("/life_index/ultraviolet/index")
        .and_then(Value::as_f64)
        .unwrap_or(3.0)
        .round() as u8;
    let uv_desc = uv_to_desc_cn(uv_index).to_owned();

    let alert = res.pointer("/alert/content/0").and_then(|a| {
        a.get("code")
            .and_then(Value::as_str)
            .and_then(map_caiyun_alert_code)
            .or_else(|| {
                a.get("title")
                    .and_then(Value::as_str)
                    .map(extract_short_alert_title)
            })
    });

    let mut minute_bars = [0.0_f32; 24];
    let mut rainy_bins = 0_usize;
    let mut first_rain_bin = None;
    let mut last_rain_bin = 0_usize;

    if let Some(arr) = res
        .pointer("/minutely/precipitation_2h")
        .and_then(Value::as_array)
    {
        for (bin, chunk) in arr.chunks(5).take(24).enumerate() {
            let avg = chunk.iter().filter_map(Value::as_f64).sum::<f64>()
                / (chunk.len().max(1) as f64);
            let norm = if avg < 0.05 {
                0.0
            } else {
                (avg / 10.0).clamp(0.10, 1.0) as f32
            };
            minute_bars[bin] = norm;
            if norm > 0.0 {
                rainy_bins += 1;
                if first_rain_bin.is_none() {
                    first_rain_bin = Some(bin);
                }
                last_rain_bin = bin;
            }
        }
    }

    let _ = (first_rain_bin, last_rain_bin);
    let radar_summary = derive_radar_summary(hero_icon, condition, &minute_bars, wind_scale);

    let prob_pct = res
        .pointer("/minutely/probability/0")
        .and_then(Value::as_f64)
        .map(|p| (p * 100.0).round() as u8)
        .unwrap_or(if rainy_bins > 0 { 80 } else { 10 });
    let (hero_sub_cn, hero_sub_val) = derive_hero_sub_metric(
        hero_icon,
        if rainy_bins > 0 || prob_pct >= 30 { Some(prob_pct) } else { None },
        rt.get("visibility").and_then(Value::as_f64),
        Some(uv_index),
        Some(pressure),
        wind_scale,
        feels_like,
        temp_c,
        None,
    );

    let mut hourly_points = Vec::with_capacity(cfg.hourly_points_count);
    if let Some(h_temps) = res
        .pointer("/hourly/temperature")
        .and_then(Value::as_array)
    {
        for item in h_temps
            .iter()
            .step_by(cfg.hourly_step_hours.max(1))
            .take(cfg.hourly_points_count)
        {
            let dt_str = item.get("datetime").and_then(Value::as_str).unwrap_or("");
            let hr_lbl = extract_hour_label(dt_str);
            let tv = item
                .get("value")
                .and_then(Value::as_f64)
                .unwrap_or(temp_c as f64)
                .round() as i32;
            hourly_points.push((hr_lbl, tv));
        }
    }
    if hourly_points.len() < 2 {
        hourly_points = default_hourly_curve(temp_c);
    }

    let sunset = res
        .pointer("/daily/astro/0/sunset/time")
        .and_then(Value::as_str)
        .unwrap_or("17:45")
        .to_owned();

    let mut daily_forecast = Vec::with_capacity(cfg.forecast_days_count);
    let d_temps = res.pointer("/daily/temperature").and_then(Value::as_array);
    let d_sky = res
        .pointer("/daily/skycon_08h_20h")
        .or_else(|| res.pointer("/daily/skycon"))
        .and_then(Value::as_array);
    let d_wind = res.pointer("/daily/wind").and_then(Value::as_array);
    let d_aqi = res
        .pointer("/daily/air_quality/aqi")
        .and_then(Value::as_array);

    if let Some(t_arr) = d_temps {
        for idx in 0..t_arr.len().min(cfg.forecast_days_count.max(4)) {
            let t_obj = &t_arr[idx];
            let date_raw = t_obj.get("date").and_then(Value::as_str).unwrap_or("");
            let (day_cn, mm_dd) = format_day_cn_and_date(date_raw, idx, cfg.tz_offset_seconds);
            let low = t_obj
                .get("min")
                .and_then(Value::as_f64)
                .unwrap_or((temp_c - 4) as f64)
                .round() as i32;
            let high = t_obj
                .get("max")
                .and_then(Value::as_f64)
                .unwrap_or((temp_c + 4) as f64)
                .round() as i32;
            let sky_code = d_sky
                .and_then(|a| a.get(idx))
                .and_then(|o| o.get("value"))
                .and_then(Value::as_str)
                .unwrap_or("CLEAR_DAY");
            let (icon, cond_full) = map_caiyun_skycon(sky_code);
            let cond_short = short_two_char_cond(cond_full);

            let (w_cn, w_sc) = d_wind
                .and_then(|a| a.get(idx))
                .and_then(|o| o.get("avg"))
                .map(|w| {
                    let sp = w.get("speed").and_then(Value::as_f64).unwrap_or(10.0);
                    let dg = w.get("direction").and_then(Value::as_f64).unwrap_or(90.0);
                    (
                        degree_to_compass_cn(dg).to_owned(),
                        kmh_to_beaufort_scale(sp),
                    )
                })
                .unwrap_or_else(|| (wind_dir.clone(), wind_scale));

            let d_aqi_val = d_aqi
                .and_then(|a| a.get(idx))
                .and_then(|o| o.pointer("/avg/chn"))
                .and_then(Value::as_f64)
                .unwrap_or(aqi as f64)
                .round() as u16;

            daily_forecast.push(DailyForecastItem {
                day_cn,
                date: mm_dd,
                icon,
                cond: cond_short.to_owned(),
                aqi_tag: aqi_to_grade_cn(d_aqi_val)
                    .chars()
                    .next()
                    .unwrap_or('优')
                    .to_string(),
                low,
                high,
                wind_cn: w_cn,
                wind_scale: w_sc,
            });
        }
    }

    let low_c = daily_forecast.first().map(|d| d.low).unwrap_or(temp_c - 5);
    let high_c = daily_forecast.first().map(|d| d.high).unwrap_or(temp_c + 5);
    let server_time = json
        .get("server_time")
        .and_then(Value::as_i64)
        .unwrap_or_else(current_unix_epoch);

    Ok(WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: String::new(),
        alert,
        aqi_badge,
        updated_at: format_tz_hhmm(server_time, cfg.tz_offset_seconds),
        page_id,
        hero_icon,
        condition: condition.to_owned(),
        hero_sub_cn,
        hero_sub_val,
        temp_c,
        feels_like,
        low_c,
        high_c,
        humidity,
        wind_dir,
        wind_scale,
        aqi_grade,
        aqi,
        uv_index,
        uv_desc,
        pressure,
        observed_sunset: Some(sunset.clone()),
        sunset,
        radar_summary,
        minute_bars,
        hourly_points,
        daily_forecast,
        observed_pressure: Some(pressure),
        observed_aqi: Some(aqi),
        observed_visibility_km: rt.get("visibility").and_then(Value::as_f64),
        observed_uv_index: Some(uv_index),
        observed_precip_prob: Some(prob_pct),
    })
}

/// 2. 墨迹天气（阿里云云市场 APPCODE 接口）解析器
pub fn fetch_moji_aliyun(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let appcode = cfg
        .moji_appcode
        .as_deref()
        .ok_or(WeatherProviderError::MissingCredentials("MOJI_APPCODE"))?;
    let base = cfg.moji_api_base.trim_end_matches('/');
    let auth = format!("APPCODE {}", appcode.trim());

    let post_moji = |path: &str, token: &str| -> Result<Value, WeatherProviderError> {
        client
            .post(format!("{base}/whapi/json/alicityweather/{path}"))
            .header("Authorization", &auth)
            .form(&[("cityId", cfg.moji_city_id.as_str()), ("token", token)])
            .send()
            .map_err(|e| WeatherProviderError::Http(e.to_string()))?
            .json()
            .map_err(|e| WeatherProviderError::Parse(e.to_string()))
    };

    let cond_json = post_moji("condition", &cfg.moji_token_condition)?;
    let h24_json = post_moji("forecast24hours", &cfg.moji_token_24h).ok();
    let d15_json = post_moji("forecast15days", &cfg.moji_token_15d).ok();
    let aqi_json = post_moji("aqi", &cfg.moji_token_aqi).ok();

    let c = cond_json
        .pointer("/data/condition")
        .ok_or_else(|| WeatherProviderError::Parse("墨迹 condition 字段缺失".into()))?;
    let temp_c = parse_i32_lossy(c.get("temp"), 20);
    let feels_like = parse_i32_lossy(c.get("realFeel"), temp_c);
    let humidity = parse_i32_lossy(c.get("humidity"), 55).clamp(0, 100) as u8;
    let pressure = parse_i32_lossy(c.get("pressure"), 1015).max(800) as u16;
    let uv_index = parse_i32_lossy(c.get("uvi"), 3).clamp(0, 15) as u8;
    let cond_str = c.get("condition").and_then(Value::as_str).unwrap_or("晴");
    let hero_icon = map_chinese_condition_icon(cond_str);
    let wind_dir = short_wind_dir_cn(c.get("windDir").and_then(Value::as_str).unwrap_or("东南风"));
    let wind_scale = parse_i32_lossy(c.get("windLevel"), 2).clamp(0, 17) as u8;
    let vis = c.get("vis").and_then(Value::as_str).unwrap_or("20000");
    let vis_km = (vis.parse::<f64>().unwrap_or(20000.0) / 1000.0).round() as u8;

    let sunset = c
        .get("sunSet")
        .and_then(Value::as_str)
        .and_then(|s| s.split_whitespace().nth(1))
        .map(|t| t.chars().take(5).collect::<String>())
        .unwrap_or_else(|| "17:40".to_owned());

    let aqi = aqi_json
        .as_ref()
        .and_then(|j| j.pointer("/data/aqi/value"))
        .map(|v| parse_i32_lossy(Some(v), 28).max(0) as u16)
        .unwrap_or(28);
    let aqi_grade = aqi_to_grade_cn(aqi).to_owned();

    let mut hourly_points = Vec::new();
    if let Some(arr) = h24_json
        .as_ref()
        .and_then(|j| j.pointer("/data/hourly"))
        .and_then(Value::as_array)
    {
        for item in arr
            .iter()
            .step_by(cfg.hourly_step_hours.max(1))
            .take(cfg.hourly_points_count)
        {
            let hr = item.get("hour").and_then(Value::as_str).unwrap_or("12");
            let tv = parse_i32_lossy(item.get("temp"), temp_c);
            hourly_points.push((format!("{hr:0>2}H"), tv));
        }
    }
    if hourly_points.len() < 2 {
        hourly_points = default_hourly_curve(temp_c);
    }

    let mut daily_forecast = Vec::new();
    if let Some(arr) = d15_json
        .as_ref()
        .and_then(|j| j.pointer("/data/forecast"))
        .and_then(Value::as_array)
    {
        for (idx, item) in arr.iter().skip(1).take(cfg.forecast_days_count.max(4)).enumerate() {
            let date_s = item.get("predictDate").and_then(Value::as_str).unwrap_or("");
            let (day_cn, mm_dd) = format_day_cn_and_date(date_s, idx, cfg.tz_offset_seconds);
            let dc = item.get("conditionDay").and_then(Value::as_str).unwrap_or("多云");
            let low = parse_i32_lossy(item.get("tempNight"), temp_c - 4);
            let high = parse_i32_lossy(item.get("tempDay"), temp_c + 4);
            let wd = short_wind_dir_cn(
                item.get("windDirDay")
                    .and_then(Value::as_str)
                    .unwrap_or("东北风"),
            );
            let wl = parse_i32_lossy(item.get("windLevelDay"), 2).clamp(0, 17) as u8;
            daily_forecast.push(DailyForecastItem {
                day_cn,
                date: mm_dd,
                icon: map_chinese_condition_icon(dc),
                cond: short_two_char_cond(dc).to_owned(),
                aqi_tag: aqi_grade.chars().next().unwrap_or('优').to_string(),
                low,
                high,
                wind_cn: wd,
                wind_scale: wl,
            });
        }
    }

    let low_c = daily_forecast.first().map(|d| d.low).unwrap_or(temp_c - 4);
    let high_c = daily_forecast.first().map(|d| d.high).unwrap_or(temp_c + 4);

    Ok(WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: String::new(),
        alert: None,
        aqi_badge: format!("空气{aqi_grade}"),
        updated_at: format_tz_hhmm(current_unix_epoch(), cfg.tz_offset_seconds),
        page_id,
        hero_icon,
        condition: cond_str.chars().take(5).collect(),
        hero_sub_cn: "能见度".to_owned(),
        hero_sub_val: format!("{vis_km}KM"),
        temp_c,
        feels_like,
        low_c,
        high_c,
        humidity,
        wind_dir,
        wind_scale,
        aqi_grade,
        aqi,
        uv_index,
        uv_desc: uv_to_desc_cn(uv_index).to_owned(),
        pressure,
        sunset,
        radar_summary: derive_radar_summary(hero_icon, &cond_str, &[0.0; 24], wind_scale),
        minute_bars: [0.0; 24],
        hourly_points,
        daily_forecast,
        observed_pressure: Some(pressure),
        observed_aqi: Some(aqi),
        observed_visibility_km: Some(f64::from(vis_km)),
        observed_uv_index: Some(uv_index),
        observed_precip_prob: None,
        observed_sunset: None,
    })
}

/// 3. 和风天气 API v7 解析器
pub fn fetch_qweather_v7(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let key = cfg
        .qweather_key
        .as_deref()
        .ok_or(WeatherProviderError::MissingCredentials("QWEATHER_KEY"))?;
    let host = cfg.qweather_host.trim_end_matches('/');
    let loc = format!("{:.2},{:.2}", cfg.longitude, cfg.latitude);

    let get_qw = |endpoint: &str| -> Result<Value, WeatherProviderError> {
        let url = format!("{host}{endpoint}?location={loc}&key={key}");
        client
            .get(&url)
            .header("X-QW-Api-Key", key)
            .send()
            .map_err(|e| WeatherProviderError::Http(e.to_string()))?
            .json()
            .map_err(|e| WeatherProviderError::Parse(e.to_string()))
    };

    let now_json = get_qw("/v7/weather/now")?;
    let min_json = get_qw("/v7/minutely/5m").ok();
    let h24_json = get_qw("/v7/weather/24h").ok();
    let d7_json = get_qw("/v7/weather/7d").ok();
    let air_json = get_qw("/v7/air/now").ok();
    let warn_json = get_qw("/v7/warning/now").ok();

    let now = now_json
        .get("now")
        .ok_or_else(|| WeatherProviderError::Parse("和风 now 字段缺失".into()))?;
    let temp_c = parse_i32_lossy(now.get("temp"), 20);
    let feels_like = parse_i32_lossy(now.get("feelsLike"), temp_c);
    let humidity = parse_i32_lossy(now.get("humidity"), 55).clamp(0, 100) as u8;
    let pressure = parse_i32_lossy(now.get("pressure"), 1015).max(800) as u16;
    let vis_km = parse_i32_lossy(now.get("vis"), 20).clamp(1, 99) as u8;
    let cond_str = now.get("text").and_then(Value::as_str).unwrap_or("多云");
    let hero_icon = map_chinese_condition_icon(cond_str);
    let wind_dir = short_wind_dir_cn(now.get("windDir").and_then(Value::as_str).unwrap_or("东南风"));
    let wind_scale = parse_i32_lossy(now.get("windScale"), 2).clamp(0, 17) as u8;

    let aqi = air_json
        .as_ref()
        .and_then(|j| j.pointer("/now/aqi"))
        .map(|v| parse_i32_lossy(Some(v), 26).max(0) as u16)
        .unwrap_or(26);
    let aqi_grade = aqi_to_grade_cn(aqi).to_owned();

    let alert = warn_json
        .as_ref()
        .and_then(|j| j.pointer("/warning/0/title"))
        .and_then(Value::as_str)
        .map(extract_short_alert_title);

    let mut minute_bars = [0.0_f32; 24];
    let mut rainy_bins = 0_usize;
    if let Some(arr) = min_json
        .as_ref()
        .and_then(|j| j.get("minutely"))
        .and_then(Value::as_array)
    {
        for (i, item) in arr.iter().take(24).enumerate() {
            let p = item
                .get("precip")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.0);
            let norm = if p <= 0.01 { 0.0 } else { (p / 2.5).clamp(0.12, 1.0) };
            minute_bars[i] = norm;
            if norm > 0.0 {
                rainy_bins += 1;
            }
        }
    }

    let _ = rainy_bins;
    let radar_summary = derive_radar_summary(hero_icon, &cond_str, &minute_bars, wind_scale);

    let mut hourly_points = Vec::new();
    if let Some(arr) = h24_json
        .as_ref()
        .and_then(|j| j.get("hourly"))
        .and_then(Value::as_array)
    {
        for item in arr
            .iter()
            .step_by(cfg.hourly_step_hours.max(1))
            .take(cfg.hourly_points_count)
        {
            let fx = item.get("fxTime").and_then(Value::as_str).unwrap_or("");
            let tv = parse_i32_lossy(item.get("temp"), temp_c);
            hourly_points.push((extract_hour_label(fx), tv));
        }
    }
    if hourly_points.len() < 2 {
        hourly_points = default_hourly_curve(temp_c);
    }

    let mut daily_forecast = Vec::new();
    let mut sunset = "17:38".to_owned();
    let mut uv_index = 3_u8;
    if let Some(arr) = d7_json
        .as_ref()
        .and_then(|j| j.get("daily"))
        .and_then(Value::as_array)
    {
        if let Some(first) = arr.first() {
            if let Some(ss) = first.get("sunset").and_then(Value::as_str) {
                sunset = ss.to_owned();
            }
            uv_index = parse_i32_lossy(first.get("uvIndex"), 3).clamp(0, 15) as u8;
        }
        for (idx, item) in arr.iter().take(cfg.forecast_days_count.max(4)).enumerate() {
            let fx_d = item.get("fxDate").and_then(Value::as_str).unwrap_or("");
            let (day_cn, mm_dd) = format_day_cn_and_date(fx_d, idx, cfg.tz_offset_seconds);
            let dc = item.get("textDay").and_then(Value::as_str).unwrap_or("多云");
            let low = parse_i32_lossy(item.get("tempMin"), temp_c - 4);
            let high = parse_i32_lossy(item.get("tempMax"), temp_c + 4);
            let wd = short_wind_dir_cn(
                item.get("windDirDay")
                    .and_then(Value::as_str)
                    .unwrap_or("东风"),
            );
            let wl = parse_i32_lossy(item.get("windScaleDay"), 2).clamp(0, 17) as u8;
            daily_forecast.push(DailyForecastItem {
                day_cn,
                date: mm_dd,
                icon: map_chinese_condition_icon(dc),
                cond: short_two_char_cond(dc).to_owned(),
                aqi_tag: aqi_grade.chars().next().unwrap_or('优').to_string(),
                low,
                high,
                wind_cn: wd,
                wind_scale: wl,
            });
        }
    }

    let low_c = daily_forecast.first().map(|d| d.low).unwrap_or(temp_c - 4);
    let high_c = daily_forecast.first().map(|d| d.high).unwrap_or(temp_c + 4);

    Ok(WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: String::new(),
        alert,
        aqi_badge: format!("空气{aqi_grade}"),
        updated_at: format_tz_hhmm(current_unix_epoch(), cfg.tz_offset_seconds),
        page_id,
        hero_icon,
        condition: cond_str.chars().take(5).collect(),
        hero_sub_cn: "能见度".to_owned(),
        hero_sub_val: format!("{vis_km}KM"),
        temp_c,
        feels_like,
        low_c,
        high_c,
        humidity,
        wind_dir,
        wind_scale,
        aqi_grade,
        aqi,
        uv_index,
        uv_desc: uv_to_desc_cn(uv_index).to_owned(),
        pressure,
        sunset,
        radar_summary,
        minute_bars,
        hourly_points,
        daily_forecast,
        observed_pressure: Some(pressure),
        observed_aqi: Some(aqi),
        observed_visibility_km: Some(f64::from(vis_km)),
        observed_uv_index: None,
        observed_precip_prob: None,
        observed_sunset: None,
    })
}

/// 4. 中央气象台 (NMC / 国家气象中心) 免 Key 直连 JSON + 网页 HTML 双解析器
pub fn fetch_nmc_cma(
    client: &Client,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let base = cfg.nmc_api_base.trim_end_matches('/');
    let url = format!("{base}/rest/weather?stationid={}", cfg.nmc_station_id.trim());
    if let Ok(resp) = client.get(&url).send()
        && let Ok(json) = resp.json::<Value>()
        && let Ok(snap) = parse_nmc_cma_json_with_cfg(&json, cfg, page_id)
    {
        return Ok(snap);
    }

    // 若 /rest/weather 返回空 data，则自动回退解析中央气象台网页 HTML (/publish/forecast/{nmc_path}.html)
    if !cfg.nmc_path.is_empty() {
        let html_url = format!("{base}/publish/forecast/{}.html", cfg.nmc_path.trim_matches('/'));
        let html = client
            .get(&html_url)
            .send()
            .map_err(|e| WeatherProviderError::Http(e.to_string()))?
            .text()
            .map_err(|e| WeatherProviderError::Parse(e.to_string()))?;
        return parse_nmc_forecast_html(&html, cfg, page_id);
    }

    Err(WeatherProviderError::Parse("中央气象台 JSON 与网页均未返回有效数据".into()))
}

pub fn parse_nmc_forecast_html(
    html: &str,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let temp_c = extract_between(html, "id=\"realTemperature\"", "</div>")
        .and_then(extract_first_i32)
        .ok_or_else(|| WeatherProviderError::Parse("中央气象台网页缺少有效实时温度".into()))?;
    let humidity = extract_between(html, "id=\"realHumidity\"", "</div>")
        .and_then(extract_first_u8)
        .unwrap_or(55);
    let cond = extract_between(html, "class=\"weatherdesc\"", "</div>")
        .map(|s| strip_html_tags(s).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "多云".to_owned());

    Ok(WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: String::new(),
        alert: None,
        aqi_badge: "空气优".into(),
        updated_at: format_tz_hhmm(current_unix_epoch(), cfg.tz_offset_seconds),
        page_id,
        hero_icon: map_chinese_condition_icon(&cond),
        condition: cond.chars().take(5).collect(),
        hero_sub_cn: derive_hero_sub_metric(map_chinese_condition_icon(&cond), None, None, None, None, 2, temp_c, temp_c, Some("17:38")).0,
        hero_sub_val: derive_hero_sub_metric(map_chinese_condition_icon(&cond), None, None, None, None, 2, temp_c, temp_c, Some("17:38")).1,
        temp_c,
        feels_like: temp_c,
        low_c: temp_c - 4,
        high_c: temp_c + 4,
        humidity,
        wind_dir: "东南风".into(),
        wind_scale: 2,
        aqi_grade: "优".into(),
        aqi: 28,
        uv_index: 3,
        uv_desc: "中".into(),
        pressure: 1015,
        sunset: "17:38".into(),
        radar_summary: derive_radar_summary(map_chinese_condition_icon(&cond), &cond, &[0.0; 24], 2),
        minute_bars: [0.0; 24],
        hourly_points: default_hourly_curve(temp_c),
        daily_forecast: default_daily_forecast(temp_c - 4, temp_c + 4, &cond, cfg.tz_offset_seconds),
        observed_pressure: None,
        observed_aqi: None,
        observed_visibility_km: None,
        observed_uv_index: None,
        observed_precip_prob: None,
        observed_sunset: None,
    })
}

pub fn parse_nmc_cma_json(
    json: &Value,
    city: &str,
    district: &str,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let mut cfg = WeatherProviderConfig::from_env();
    cfg.city = city.to_owned();
    cfg.district = district.to_owned();
    parse_nmc_cma_json_with_cfg(json, &cfg, page_id)
}

pub fn parse_nmc_cma_json_with_cfg(
    json: &Value,
    cfg: &WeatherProviderConfig,
    page_id: u8,
) -> Result<WeatherSnapshot, WeatherProviderError> {
    let data = json
        .get("data")
        .filter(|v| v.is_object())
        .ok_or_else(|| WeatherProviderError::Parse("中央气象台缺少有效 data 对象".into()))?;
    let real_w = data
        .pointer("/real/weather")
        .ok_or_else(|| WeatherProviderError::Parse("缺少 real.weather 字段".into()))?;

    let temp_c = real_w
        .get("temperature")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && (-90.0..=65.0).contains(value))
        .ok_or_else(|| WeatherProviderError::Parse("中央气象台缺少有效实时温度".into()))?
        .round() as i32;
    let feels_like = real_w
        .get("feelst")
        .and_then(Value::as_f64)
        .unwrap_or(temp_c as f64)
        .round() as i32;
    let humidity = real_w
        .get("humidity")
        .and_then(Value::as_f64)
        .unwrap_or(55.0)
        .clamp(0.0, 100.0)
        .round() as u8;
    let pressure = real_w
        .get("airpressure")
        .and_then(Value::as_f64)
        .filter(|&p| p > 500.0 && p < 1200.0)
        .unwrap_or(1015.0)
        .round() as u16;
    let cond_raw = real_w
        .get("info")
        .and_then(Value::as_str)
        .filter(|&s| s != "-" && s != "9999")
        .unwrap_or("晴");
    let hero_icon = map_chinese_condition_icon(cond_raw);

    let wind_dir = short_wind_dir_cn(
        data.pointer("/real/wind/direct")
            .and_then(Value::as_str)
            .unwrap_or("东南风"),
    );
    let wind_power_str = data
        .pointer("/real/wind/power")
        .and_then(Value::as_str)
        .unwrap_or("2级");
    let wind_scale = wind_power_str
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse::<u8>()
        .unwrap_or(2);

    let aqi = data
        .pointer("/air/aqi")
        .and_then(Value::as_u64)
        .unwrap_or(28) as u16;
    let aqi_grade = aqi_to_grade_cn(aqi).to_owned();

    let alert = data
        .pointer("/real/warn/alert")
        .and_then(Value::as_str)
        .filter(|&s| s != "9999" && !s.is_empty())
        .map(extract_short_alert_title);

    let mut hourly_points = Vec::new();
    if let Some(arr) = data.get("passedchart").and_then(Value::as_array) {
        for item in arr.iter().take(cfg.hourly_points_count).rev() {
            let tm = item.get("time").and_then(Value::as_str).unwrap_or("");
            let tv = item
                .get("temperature")
                .and_then(Value::as_f64)
                .unwrap_or(temp_c as f64)
                .round() as i32;
            hourly_points.push((extract_hour_label(tm), tv));
        }
    }
    if hourly_points.len() < 2 {
        hourly_points = default_hourly_curve(temp_c);
    }

    let mut daily_forecast = Vec::new();
    if let Some(arr) = data
        .pointer("/predict/detail")
        .and_then(Value::as_array)
    {
        for (idx, item) in arr.iter().take(cfg.forecast_days_count.max(4)).enumerate() {
            let date_s = item.get("date").and_then(Value::as_str).unwrap_or("");
            let (day_cn, mm_dd) = format_day_cn_and_date(date_s, idx, cfg.tz_offset_seconds);
            let day_info = item
                .pointer("/day/weather/info")
                .and_then(Value::as_str)
                .filter(|&s| s != "9999")
                .or_else(|| item.pointer("/night/weather/info").and_then(Value::as_str))
                .unwrap_or("晴");
            let high = parse_i32_lossy(item.pointer("/day/weather/temperature"), temp_c + 4);
            let low = parse_i32_lossy(item.pointer("/night/weather/temperature"), temp_c - 4);
            let (low, high) = if low == 9999 {
                (high - 8, high)
            } else if high == 9999 {
                (low, low + 8)
            } else {
                (low.min(high), low.max(high))
            };
            let wd = short_wind_dir_cn(
                item.pointer("/day/wind/direct")
                    .and_then(Value::as_str)
                    .filter(|&s| s != "9999")
                    .unwrap_or("微风"),
            );
            daily_forecast.push(DailyForecastItem {
                day_cn,
                date: mm_dd,
                icon: map_chinese_condition_icon(day_info),
                cond: short_two_char_cond(day_info).to_owned(),
                aqi_tag: aqi_grade.chars().next().unwrap_or('优').to_string(),
                low,
                high,
                wind_cn: wd,
                wind_scale,
            });
        }
    }

    let low_c = daily_forecast.first().map(|d| d.low).unwrap_or(temp_c - 4);
    let high_c = daily_forecast.first().map(|d| d.high).unwrap_or(temp_c + 4);

    Ok(WeatherSnapshot {
        city: cfg.city.clone(),
        district: cfg.district.clone(),
        source_cn: String::new(),
        source_tag: String::new(),
        alert,
        aqi_badge: format!("空气{aqi_grade}"),
        updated_at: format_tz_hhmm(current_unix_epoch(), cfg.tz_offset_seconds),
        page_id,
        hero_icon,
        condition: cond_raw.chars().take(5).collect(),
        hero_sub_cn: derive_hero_sub_metric(hero_icon, None, None, None, Some(pressure), wind_scale, feels_like, temp_c, Some("17:35")).0,
        hero_sub_val: derive_hero_sub_metric(hero_icon, None, None, None, Some(pressure), wind_scale, feels_like, temp_c, Some("17:35")).1,
        temp_c,
        feels_like,
        low_c,
        high_c,
        humidity,
        wind_dir,
        wind_scale,
        aqi_grade,
        aqi,
        uv_index: 3,
        uv_desc: "中".to_owned(),
        pressure,
        sunset: "17:35".to_owned(),
        radar_summary: derive_radar_summary(hero_icon, cond_raw, &[0.0; 24], wind_scale),
        minute_bars: [0.0; 24],
        hourly_points,
        daily_forecast,
        observed_pressure: Some(pressure),
        observed_aqi: Some(aqi),
        observed_visibility_km: None,
        observed_uv_index: None,
        observed_precip_prob: None,
        observed_sunset: None,
    })
}


fn extract_between<'a>(text: &'a str, start_pat: &str, end_pat: &str) -> Option<&'a str> {
    let s_idx = text.find(start_pat)? + start_pat.len();
    let rem = &text[s_idx..];
    let e_idx = rem.find(end_pat)?;
    Some(&rem[..e_idx])
}

fn extract_js_var_json(text: &str, var_name: &str) -> Option<Value> {
    let pos = text.find(var_name)?;
    let after = &text[pos + var_name.len()..];
    let eq_pos = after.find('=')?;
    let json_start = after[eq_pos + 1..].find('{')? + eq_pos + 1;
    let slice = &after[json_start..];
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut esc = false;
    for (i, ch) in slice.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        if ch == '\\' && in_str {
            esc = true;
            continue;
        }
        if ch == '"' {
            in_str = !in_str;
            continue;
        }
        if !in_str {
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&slice[..=i]).ok();
                }
            }
        }
    }
    None
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn extract_first_i32(s: &str) -> Option<i32> {
    let mut buf = String::new();
    for ch in s.chars() {
        if (ch == '-' && buf.is_empty()) || ch.is_ascii_digit() {
            buf.push(ch);
        } else if !buf.is_empty() && buf != "-" {
            break;
        } else {
            buf.clear();
        }
    }
    buf.parse::<i32>().ok()
}

fn extract_last_i32(s: &str) -> Option<i32> {
    let mut last = None;
    let mut buf = String::new();
    for ch in s.chars() {
        if (ch == '-' && buf.is_empty()) || ch.is_ascii_digit() {
            buf.push(ch);
        } else {
            if let Ok(v) = buf.parse::<i32>() {
                last = Some(v);
            }
            buf.clear();
        }
    }
    if let Ok(v) = buf.parse::<i32>() {
        last = Some(v);
    }
    last
}

fn extract_first_u8(s: &str) -> Option<u8> {
    extract_first_i32(s).map(|v| v.clamp(0, 100) as u8)
}

fn extract_first_u16(s: &str) -> Option<u16> {
    extract_first_i32(s).map(|v| v.max(0) as u16)
}

fn parse_i32_opt(val: Option<&Value>) -> Option<i32> {
    let v = val?;
    if let Some(n) = v.as_i64() {
        Some(n as i32)
    } else if let Some(f) = v.as_f64() {
        Some(f.round() as i32)
    } else if let Some(s) = v.as_str() {
        s.trim().parse::<f64>().ok().map(|f| f.round() as i32)
    } else {
        None
    }
}

fn parse_i32_lossy(val: Option<&Value>, default: i32) -> i32 {
    parse_i32_opt(val).unwrap_or(default)
}


pub fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

pub fn env_parse<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<T>().ok())
        .unwrap_or(default)
}

pub fn env_bool(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            _ => default,
        },
        Err(_) => default,
    }
}

pub fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_weathercn_alias_selects_the_right_provider() {
        assert_eq!(
            ProviderPreference::from_str_lossy("weathercn"),
            ProviderPreference::WeatherCnWeb
        );
    }

    #[test]
    fn malformed_weather_sources_do_not_fabricate_current_temperatures() {
        let config = WeatherProviderConfig::from_env();
        assert!(parse_weather_com_cn_web_payload("", "", &config, 2).is_err());
        assert!(parse_moji_web_html("<div class=\"wea_weather\"><em>?</em></div>", &config, 2).is_err());
        assert!(parse_nmc_forecast_html("<html>unavailable</html>", &config, 2).is_err());
        let missing_temperature = serde_json::json!({
            "data": {"real": {"weather": {"info": "晴"}}}
        });
        assert!(parse_nmc_cma_json_with_cfg(&missing_temperature, &config, 2).is_err());
    }
}
