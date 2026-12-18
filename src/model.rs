use std::io::Cursor;
use std::path::Path;

use image::GrayImage;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::provider::{env_bool, env_or, env_parse, load_dotenv_if_present};

pub const DISPLAY_WIDTH: u32 = 400;
pub const DISPLAY_HEIGHT: u32 = 300;
pub const DEFAULT_TZ_OFFSET_SECONDS: i32 = 8 * 3600;
pub const SHANGHAI_UTC_OFFSET_SECONDS: i32 = DEFAULT_TZ_OFFSET_SECONDS;

/// 16 种细粒度气象现象图标分类（全面覆盖晴/夜/多云/阴/雨/暴雨/雷暴/雨夹雪/冰雹/小雪/暴雪/雾/霾/沙尘/大风）
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum WeatherIconKind {
    Sunny,
    ClearNight,
    PartlyCloudy,
    PartlyCloudyNight,
    Cloudy,
    #[serde(alias = "Rain")]
    LightRain,
    HeavyRain,
    ThunderRain,
    Sleet,
    Hail,
    #[serde(alias = "Snow")]
    LightSnow,
    HeavySnow,
    #[serde(alias = "FogHaze")]
    Fog,
    Haze,
    SandDust,
    Wind,
}

impl WeatherIconKind {
    /// 气象灾害/显著天气优先级（用于多源共识聚合时保留更需关注的现象）
    pub fn severity_rank(self) -> u8 {
        match self {
            Self::Hail => 100,
            Self::ThunderRain => 95,
            Self::HeavySnow => 90,
            Self::HeavyRain => 85,
            Self::Sleet => 80,
            Self::SandDust => 75,
            Self::LightSnow => 70,
            Self::LightRain => 65,
            Self::Wind => 60,
            Self::Fog => 55,
            Self::Haze => 50,
            Self::Cloudy => 30,
            Self::PartlyCloudy | Self::PartlyCloudyNight => 20,
            Self::Sunny | Self::ClearNight => 10,
        }
    }

    /// 是否属于降水类现象（雨/雪/雨夹雪/冰雹/雷阵雨）
    pub fn is_precipitation(self) -> bool {
        matches!(
            self,
            Self::LightRain
                | Self::HeavyRain
                | Self::ThunderRain
                | Self::Sleet
                | Self::Hail
                | Self::LightSnow
                | Self::HeavySnow
        )
    }

    /// 是否属于需要反白胶囊高亮提示的恶劣或显著天气
    pub fn is_notable_alert_weather(self) -> bool {
        matches!(
            self,
            Self::HeavyRain
                | Self::ThunderRain
                | Self::Sleet
                | Self::Hail
                | Self::LightSnow
                | Self::HeavySnow
                | Self::Fog
                | Self::Haze
                | Self::SandDust
                | Self::Wind
        )
    }

    /// 是否属于降雪类现象
    pub fn is_snow(self) -> bool {
        matches!(self, Self::LightSnow | Self::HeavySnow)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DailyForecastItem {
    pub day_cn: String,
    pub date: String,
    pub icon: WeatherIconKind,
    pub cond: String,
    pub aqi_tag: String,
    pub low: i32,
    pub high: i32,
    pub wind_cn: String,
    pub wind_scale: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherSnapshot {
    pub city: String,
    pub district: String,
    pub source_cn: String,
    pub source_tag: String,
    pub alert: Option<String>,
    pub aqi_badge: String,
    pub updated_at: String,
    pub page_id: u8,
    pub hero_icon: WeatherIconKind,
    pub condition: String,
    pub hero_sub_cn: String,
    pub hero_sub_val: String,
    pub temp_c: i32,
    pub feels_like: i32,
    pub low_c: i32,
    pub high_c: i32,
    pub humidity: u8,
    pub wind_dir: String,
    pub wind_scale: u8,
    pub aqi_grade: String,
    pub aqi: u16,
    pub uv_index: u8,
    pub uv_desc: String,
    pub pressure: u16,
    pub sunset: String,
    pub radar_summary: String,
    pub minute_bars: [f32; 24],
    pub hourly_points: Vec<(String, i32)>,
    pub daily_forecast: Vec<DailyForecastItem>,
    /// 以下为聚合阶段防污染标记：仅当信源实际提供观测值时才参与中位数融合
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_pressure: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_aqi: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_visibility_km: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_uv_index: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_precip_prob: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_sunset: Option<String>,
}

/// 全量环境驱动的画面排版与视觉风格配置（可通过 `.env` 或环境变量动态控制）
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WeatherRenderConfig {
    pub previous_frame_hash: Option<String>,
    pub header_badge: String,
    pub trend_badge: String,
    pub trend_title: String,
    pub label_feels_like: String,
    pub label_humidity: String,
    pub label_aqi: String,
    pub margin_px: i32,
    pub card_border_px: u32,
    pub card_shadow_px: u32,
    pub hero_temp_shadow: bool,
    pub invert_masthead: bool,
    pub invert_today_header: bool,
    pub forecast_days: usize,
    pub hourly_points: usize,
}

impl Default for WeatherRenderConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl WeatherRenderConfig {
    pub fn from_env() -> Self {
        load_dotenv_if_present();
        Self {
            previous_frame_hash: None,
            header_badge: env_or("WEATHER_HEADER_BADGE", "气象站"),
            trend_badge: env_or("WEATHER_TREND_BADGE", "24H"),
            trend_title: env_or("WEATHER_TREND_TITLE", "趋势"),
            label_feels_like: env_or("WEATHER_LABEL_FEELS", "体感"),
            label_humidity: env_or("WEATHER_LABEL_HUMIDITY", "湿度"),
            label_aqi: env_or("WEATHER_LABEL_AQI", "空气"),
            margin_px: env_parse("WEATHER_MARGIN_PX", 4_i32).clamp(2, 8),
            card_border_px: env_parse("WEATHER_CARD_BORDER_PX", 2_u32).clamp(1, 3),
            card_shadow_px: env_parse("WEATHER_CARD_SHADOW_PX", 2_u32).clamp(0, 4),
            hero_temp_shadow: env_bool("WEATHER_HERO_TEMP_SHADOW", true),
            invert_masthead: env_bool("WEATHER_INVERT_MASTHEAD", true),
            invert_today_header: env_bool("WEATHER_INVERT_TODAY_HEADER", true),
            forecast_days: env_parse("WEATHER_FORECAST_DAYS", 4_usize).clamp(3, 5),
            hourly_points: env_parse("WEATHER_HOURLY_POINTS", 5_usize).clamp(3, 7),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublishDecision {
    Publish,
    Unchanged,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MonochromeFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub sha256: String,
}

impl MonochromeFrame {
    pub fn png_bytes(&self) -> Result<Vec<u8>, WeatherRenderError> {
        let image = GrayImage::from_raw(self.width, self.height, self.pixels.clone())
            .ok_or(WeatherRenderError::InvalidFrame)?;
        let mut output = Cursor::new(Vec::new());
        image::DynamicImage::ImageLuma8(image)
            .write_to(&mut output, image::ImageFormat::Png)
            .map_err(WeatherRenderError::Image)?;
        Ok(output.into_inner())
    }

    pub fn write_png(&self, path: impl AsRef<Path>) -> Result<(), WeatherRenderError> {
        std::fs::write(path, self.png_bytes()?)
            .map_err(image::ImageError::IoError)
            .map_err(WeatherRenderError::Image)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WeatherRenderOutput {
    pub snapshot: WeatherSnapshot,
    pub frame: MonochromeFrame,
    pub visible_text: Vec<String>,
    pub publish_decision: PublishDecision,
}

#[derive(Debug, Error)]
pub enum WeatherRenderError {
    #[error("画布尺寸无效")]
    InvalidFrame,
    #[error("写入或编码 PNG 失败：{0}")]
    Image(#[source] image::ImageError),
}
