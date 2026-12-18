pub mod icons;
pub mod location;
pub mod model;
pub mod presets;
pub mod provider;
pub mod publisher;
pub mod renderer;
pub mod weather_logic;

pub use location::{
    BUILTIN_LOCATIONS_JSON, LocationEntry, find_nearest_location, haversine_km,
    load_location_catalog, lookup_china_city_defaults, lookup_city_defaults_with_file,
    normalize_china_lon_lat, resolve_location_query, search_locations,
};
pub use model::{
    DEFAULT_TZ_OFFSET_SECONDS, DISPLAY_HEIGHT, DISPLAY_WIDTH, DailyForecastItem, MonochromeFrame,
    PublishDecision, SHANGHAI_UTC_OFFSET_SECONDS, WeatherIconKind, WeatherRenderConfig,
    WeatherRenderError, WeatherRenderOutput, WeatherSnapshot,
};
pub use presets::{
    ALL_PRESET_NAMES, preset_by_name, preset_clear_night, preset_cloudy_overcast, preset_cold_snow,
    preset_dense_fog, preset_hail_storm, preset_heavy_haze, preset_heavy_rain, preset_heavy_snow,
    preset_light_rain, preset_rain_radar, preset_sandstorm, preset_sleet_freezing,
    preset_sunny_clear, preset_typhoon_wind,
};
pub use provider::{
    ProviderPreference, WeatherProviderConfig, WeatherProviderError, aggregate_weather_snapshots,
    build_http_client, env_bool, env_or, env_parse, fetch_aggregated_weather, fetch_caiyun_v26,
    fetch_moji_aliyun, fetch_moji_web_html, fetch_nmc_cma, fetch_open_meteo_grid,
    fetch_qweather_v7, fetch_weather_com_cn_web, fetch_weather_snapshot,
    fetch_weather_snapshot_with_client, load_dotenv_from_path, load_dotenv_if_present,
    non_empty_env, parse_caiyun_v26_json, parse_caiyun_v26_json_with_cfg, parse_moji_web_html,
    parse_nmc_cma_json, parse_nmc_cma_json_with_cfg, parse_nmc_forecast_html,
    parse_open_meteo_json, parse_weather_com_cn_web_payload,
};
pub use publisher::{
    CODEX_RESERVED_PAGE_ID, DEFAULT_DEVICE_ID, DEFAULT_WEATHER_PAGE_ID, FramePublisher,
    ZectrixPublishError, ZectrixPublisher, ZectrixPublisherConfig, validate_weather_page_id,
    validate_weather_page_id_with_reserved,
};
pub use renderer::render_weather_dashboard;
pub use weather_logic::{
    apply_day_night_icon, aqi_to_grade_cn, degree_to_compass_cn, derive_hero_sub_metric, derive_radar_summary,
    kmh_to_beaufort_scale, map_caiyun_skycon, map_chinese_condition_icon, map_wmo_weather_code,
    short_two_char_cond, uv_to_desc_cn,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_14_presets_render_cleanly_to_400x300_1bit() {
        for &name in ALL_PRESET_NAMES {
            let snap = preset_by_name(name, 2)
                .unwrap_or_else(|| panic!("preset {name} should exist"));
            let out = render_weather_dashboard(snap, WeatherRenderConfig::default())
                .unwrap_or_else(|e| panic!("preset {name} failed to render: {e}"));
            assert_eq!(out.frame.width, DISPLAY_WIDTH);
            assert_eq!(out.frame.height, DISPLAY_HEIGHT);
            assert_eq!(out.frame.pixels.len(), (DISPLAY_WIDTH * DISPLAY_HEIGHT) as usize);
            assert!(
                out.frame.pixels.iter().all(|&p| p == 0 || p == 255),
                "preset {name} emitted non-1bit gray pixels"
            );
            assert_eq!(out.publish_decision, PublishDecision::Publish);
        }
    }

    #[test]
    fn unchanged_hash_skips_republish() {
        let first = render_weather_dashboard(preset_rain_radar(2), WeatherRenderConfig::default())
            .expect("first render");
        let mut cfg = WeatherRenderConfig::default();
        cfg.previous_frame_hash = Some(first.frame.sha256.clone());
        let second = render_weather_dashboard(preset_rain_radar(2), cfg).expect("second render");
        assert_eq!(second.publish_decision, PublishDecision::Unchanged);
        assert_eq!(second.frame.sha256, first.frame.sha256);
    }

    #[test]
    fn blizzard_and_sandstorm_are_not_misclassified_as_thunder() {
        assert_eq!(map_chinese_condition_icon("暴雪"), WeatherIconKind::HeavySnow);
        assert_eq!(map_chinese_condition_icon("大暴雪"), WeatherIconKind::HeavySnow);
        assert_eq!(map_chinese_condition_icon("沙尘暴"), WeatherIconKind::SandDust);
        assert_eq!(map_chinese_condition_icon("强沙尘暴"), WeatherIconKind::SandDust);
        assert_eq!(map_chinese_condition_icon("雨夹雪"), WeatherIconKind::Sleet);
        assert_eq!(map_chinese_condition_icon("冻雨"), WeatherIconKind::Sleet);
        assert_eq!(map_chinese_condition_icon("冰雹"), WeatherIconKind::Hail);
        assert_eq!(map_chinese_condition_icon("暴雨"), WeatherIconKind::HeavyRain);
        assert_eq!(map_chinese_condition_icon("雷阵雨"), WeatherIconKind::ThunderRain);
        assert_eq!(map_chinese_condition_icon("大雾"), WeatherIconKind::Fog);
        assert_eq!(map_chinese_condition_icon("重度霾"), WeatherIconKind::Haze);
        assert_eq!(map_chinese_condition_icon("台风"), WeatherIconKind::Wind);
    }

    #[test]
    fn radar_summary_is_phenomenon_aware() {
        let mut bars = [0.0_f32; 24];
        bars[0] = 0.6;
        bars[1] = 0.7;
        bars[2] = 0.5;
        let snow_msg = derive_radar_summary(WeatherIconKind::LightSnow, "中雪", &bars, 3);
        assert!(snow_msg.contains("雪"), "got: {snow_msg}");
        assert!(!snow_msg.contains("无雨"), "got: {snow_msg}");

        let zeros = [0.0_f32; 24];
        assert!(derive_radar_summary(WeatherIconKind::Fog, "浓雾", &zeros, 1).contains("雾"));
        assert!(derive_radar_summary(WeatherIconKind::SandDust, "沙尘暴", &zeros, 6).contains("沙尘"));
        assert!(derive_radar_summary(WeatherIconKind::Haze, "中度霾", &zeros, 1).contains("扩散"));
        assert!(derive_radar_summary(WeatherIconKind::Wind, "大风", &zeros, 8).contains("风"));
    }

    #[test]
    fn aggregation_respects_severity_and_avoids_default_pollution() {
        let cfg = WeatherProviderConfig::from_env();
        let mut s1 = preset_sunny_clear(2);
        s1.pressure = 1015;
        s1.observed_pressure = None; // synthetic fallback, must NOT pollute
        s1.aqi = 26;
        s1.observed_aqi = None;

        let mut s2 = preset_sandstorm(2);
        s2.pressure = 998;
        s2.observed_pressure = Some(998);
        s2.aqi = 310;
        s2.observed_aqi = Some(310);

        let merged = aggregate_weather_snapshots(&[s1, s2], &cfg, 2);
        assert_eq!(merged.hero_icon, WeatherIconKind::SandDust);
        assert_eq!(merged.pressure, 998);
        assert_eq!(merged.aqi, 310);
    }

    #[test]
    fn day_night_icon_switches_cleanly_after_sunset() {
        assert_eq!(
            apply_day_night_icon(WeatherIconKind::Sunny, "21:30", Some("06:15"), Some("18:40")),
            WeatherIconKind::ClearNight
        );
        assert_eq!(
            apply_day_night_icon(WeatherIconKind::PartlyCloudy, "04:50", Some("06:15"), Some("18:40")),
            WeatherIconKind::PartlyCloudyNight
        );
        assert_eq!(
            apply_day_night_icon(WeatherIconKind::Sunny, "14:00", Some("06:15"), Some("18:40")),
            WeatherIconKind::Sunny
        );
    }

    #[test]
    fn long_city_name_with_alert_renders_cleanly_without_overflow() {
        let mut snap = preset_heavy_snow(2);
        snap.city = "呼伦贝尔市".into();
        snap.district = "满洲里口岸区".into();
        snap.alert = Some("暴雪橙色预警".into());
        let out = render_weather_dashboard(snap, WeatherRenderConfig::default()).unwrap();
        assert_eq!(out.frame.width, DISPLAY_WIDTH);
        assert_eq!(out.frame.height, DISPLAY_HEIGHT);
    }

    #[test]
    fn open_meteo_extracts_real_sunset_uv_visibility_and_precip_prob() {
        let cfg = WeatherProviderConfig::from_env();
        let sample = serde_json::json!({
            "current": {
                "temperature_2m": 18.2,
                "relative_humidity_2m": 52,
                "apparent_temperature": 17.5,
                "is_day": 1,
                "precipitation": 0.0,
                "weather_code": 0,
                "surface_pressure": 1012.4,
                "wind_speed_10m": 8.0,
                "wind_direction_10m": 120.0,
                "visibility": 18500.0
            },
            "daily": {
                "time": ["2026-06-18"],
                "weather_code": [0],
                "temperature_2m_min": [12.0],
                "temperature_2m_max": [24.0],
                "sunset": ["2026-06-18T19:42"],
                "uv_index_max": [7.4],
                "precipitation_probability_max": [15]
            }
        });
        let snap = parse_open_meteo_json(&sample, &cfg, 2).unwrap();
        assert_eq!(snap.sunset, "19:42");
        assert_eq!(snap.observed_sunset.as_deref(), Some("19:42"));
        assert_eq!(snap.uv_index, 7);
        assert_eq!(snap.observed_uv_index, Some(7));
        assert_eq!(snap.observed_precip_prob, Some(15));
        assert!((snap.observed_visibility_km.unwrap() - 18.5).abs() < 0.01);
    }
}
