use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, Timelike};

use crate::model::{DailyForecastItem, WeatherIconKind};

/// WMO 国际气象代码映射（完整区分毛毛雨/冻雨/小中大雨/小中大雪/冰粒/雷阵雨/冰雹及昼夜）
pub fn map_wmo_weather_code(code: i32, is_day: bool) -> (WeatherIconKind, &'static str) {
    match code {
        0 => {
            if is_day {
                (WeatherIconKind::Sunny, "晴朗")
            } else {
                (WeatherIconKind::ClearNight, "晴夜")
            }
        }
        1 | 2 => {
            if is_day {
                (WeatherIconKind::PartlyCloudy, "晴间多云")
            } else {
                (WeatherIconKind::PartlyCloudyNight, "夜间多云")
            }
        }
        3 => (WeatherIconKind::Cloudy, "阴天"),
        45 => (WeatherIconKind::Fog, "大雾"),
        48 => (WeatherIconKind::Fog, "冻雾"),
        51 | 53 => (WeatherIconKind::LightRain, "毛毛雨"),
        55 => (WeatherIconKind::LightRain, "细雨"),
        56 | 57 => (WeatherIconKind::Sleet, "冻雨"),
        61 => (WeatherIconKind::LightRain, "小雨"),
        63 => (WeatherIconKind::HeavyRain, "中雨"),
        65 => (WeatherIconKind::HeavyRain, "大雨"),
        66 | 67 => (WeatherIconKind::Sleet, "冻雨"),
        71 => (WeatherIconKind::LightSnow, "小雪"),
        73 => (WeatherIconKind::HeavySnow, "中雪"),
        75 => (WeatherIconKind::HeavySnow, "大雪"),
        77 => (WeatherIconKind::Hail, "冰粒"),
        80 => (WeatherIconKind::LightRain, "阵雨"),
        81 => (WeatherIconKind::HeavyRain, "中阵雨"),
        82 => (WeatherIconKind::HeavyRain, "暴雨"),
        85 => (WeatherIconKind::LightSnow, "阵雪"),
        86 => (WeatherIconKind::HeavySnow, "强阵雪"),
        95 => (WeatherIconKind::ThunderRain, "雷阵雨"),
        96 | 99 => (WeatherIconKind::Hail, "雷暴冰雹"),
        _ => {
            if is_day {
                (WeatherIconKind::PartlyCloudy, "多云")
            } else {
                (WeatherIconKind::PartlyCloudyNight, "夜间多云")
            }
        }
    }
}

/// 彩云天气 Skycon 映射（区分昼夜、轻重雨雪、雾与霾、沙尘与大风）
pub fn map_caiyun_skycon(code: &str) -> (WeatherIconKind, &'static str) {
    match code {
        "CLEAR_DAY" => (WeatherIconKind::Sunny, "晴朗"),
        "CLEAR_NIGHT" => (WeatherIconKind::ClearNight, "晴夜"),
        "PARTLY_CLOUDY_DAY" => (WeatherIconKind::PartlyCloudy, "晴间多云"),
        "PARTLY_CLOUDY_NIGHT" => (WeatherIconKind::PartlyCloudyNight, "夜间多云"),
        "CLOUDY" => (WeatherIconKind::Cloudy, "阴天"),
        "LIGHT_HAZE" => (WeatherIconKind::Haze, "轻度霾"),
        "MODERATE_HAZE" => (WeatherIconKind::Haze, "中度霾"),
        "HEAVY_HAZE" => (WeatherIconKind::Haze, "重度霾"),
        "FOG" => (WeatherIconKind::Fog, "大雾"),
        "LIGHT_RAIN" => (WeatherIconKind::LightRain, "小雨"),
        "MODERATE_RAIN" => (WeatherIconKind::HeavyRain, "中雨"),
        "HEAVY_RAIN" => (WeatherIconKind::HeavyRain, "大雨"),
        "STORM_RAIN" => (WeatherIconKind::HeavyRain, "暴雨"),
        "LIGHT_SNOW" => (WeatherIconKind::LightSnow, "小雪"),
        "MODERATE_SNOW" => (WeatherIconKind::HeavySnow, "中雪"),
        "HEAVY_SNOW" => (WeatherIconKind::HeavySnow, "大雪"),
        "STORM_SNOW" => (WeatherIconKind::HeavySnow, "暴雪"),
        "DUST" => (WeatherIconKind::SandDust, "浮尘"),
        "SAND" => (WeatherIconKind::SandDust, "扬沙"),
        "WIND" => (WeatherIconKind::Wind, "大风"),
        _ => (WeatherIconKind::PartlyCloudy, "多云"),
    }
}

/// 中文实况天气现象精细化分类（严格按复合词优先匹配，修复“暴雪/沙尘暴误判为雷阵雨”缺陷）
pub fn map_chinese_condition_icon(cond: &str) -> WeatherIconKind {
    // 1. 强对流与冰雹
    if cond.contains("雹") {
        WeatherIconKind::Hail
    // 2. 冻雨与雨夹雪
    } else if cond.contains("冻雨") || cond.contains("雨夹雪") || cond.contains("雨雪") {
        WeatherIconKind::Sleet
    // 3. 雷电类降水（仅匹配“雷”，不再误吞“暴雪/沙尘暴”）
    } else if cond.contains("雷") {
        WeatherIconKind::ThunderRain
    // 4. 沙尘暴 / 扬沙 / 浮尘
    } else if cond.contains("沙") || cond.contains("尘") {
        WeatherIconKind::SandDust
    // 5. 暴雪 / 大雪 / 中雪 vs 小雪 / 阵雪
    } else if cond.contains("暴雪") || cond.contains("大雪") || cond.contains("中雪") {
        WeatherIconKind::HeavySnow
    } else if cond.contains("雪") || cond.contains("冰粒") {
        WeatherIconKind::LightSnow
    // 6. 暴雨 / 大雨 / 中雨 vs 小雨 / 阵雨
    } else if cond.contains("暴雨") || cond.contains("大雨") || cond.contains("中雨") {
        WeatherIconKind::HeavyRain
    } else if cond.contains("雨") {
        WeatherIconKind::LightRain
    // 7. 霾 vs 雾（独立区分）
    } else if cond.contains("霾") {
        WeatherIconKind::Haze
    } else if cond.contains("雾") {
        WeatherIconKind::Fog
    // 8. 台风 / 大风
    } else if cond.contains("台风")
        || cond.contains("飓风")
        || cond.contains("龙卷")
        || cond.contains("大风")
        || cond.contains("狂风")
        || cond.contains("烈风")
    {
        WeatherIconKind::Wind
    // 9. 阴 / 多云 / 晴（支持夜间）
    } else if cond.contains("阴") {
        WeatherIconKind::Cloudy
    } else if cond.contains("多云") || cond.contains("少云") {
        if cond.contains("夜") {
            WeatherIconKind::PartlyCloudyNight
        } else {
            WeatherIconKind::PartlyCloudy
        }
    } else if cond.contains("晴夜") || (cond.contains("夜") && cond.contains("晴")) {
        WeatherIconKind::ClearNight
    } else {
        WeatherIconKind::Sunny
    }
}

/// 预报卡片 2 字精炼天气描述（确保 4 日卡片排版紧凑不溢出）
pub fn short_two_char_cond(cond: &str) -> &'static str {
    if cond.contains("雹") {
        "冰雹"
    } else if cond.contains("冻雨") {
        "冻雨"
    } else if cond.contains("雨夹雪") || cond.contains("雨雪") {
        "夹雪"
    } else if cond.contains("雷") {
        "雷雨"
    } else if cond.contains("沙尘") {
        "沙尘"
    } else if cond.contains("扬沙") {
        "扬沙"
    } else if cond.contains("浮尘") {
        "浮尘"
    } else if cond.contains("暴雪") {
        "暴雪"
    } else if cond.contains("大雪") {
        "大雪"
    } else if cond.contains("中雪") {
        "中雪"
    } else if cond.contains("阵雪") {
        "阵雪"
    } else if cond.contains("雪") {
        "小雪"
    } else if cond.contains("暴雨") {
        "暴雨"
    } else if cond.contains("大雨") {
        "大雨"
    } else if cond.contains("中雨") {
        "中雨"
    } else if cond.contains("阵雨") {
        "阵雨"
    } else if cond.contains("雨") {
        "小雨"
    } else if cond.contains("霾") {
        "雾霾"
    } else if cond.contains("雾") {
        "大雾"
    } else if cond.contains("台风") || cond.contains("飓风") {
        "台风"
    } else if cond.contains("大风") || cond.contains("狂风") {
        "大风"
    } else if cond.contains("多云") || cond.contains("少云") {
        "多云"
    } else if cond.contains("阴") {
        "阴天"
    } else if cond.contains("晴夜") {
        "晴夜"
    } else {
        "晴朗"
    }
}

/// 根据具体气象现象与分钟级降水柱，动态合成贴合当前天气的短临摘要
/// 彻底修复“下雪/雨夹雪/大雾/沙尘也统一显示‘降水’或‘无雨’”的问题
pub fn derive_radar_summary(
    icon: WeatherIconKind,
    condition: &str,
    minute_bars: &[f32; 24],
    wind_scale: u8,
) -> String {
    let mut active_bins = 0_usize;
    let mut first_bin: Option<usize> = None;
    let mut last_bin = 0_usize;
    for (idx, &v) in minute_bars.iter().enumerate() {
        if v > 0.05 {
            active_bins += 1;
            if first_bin.is_none() {
                first_bin = Some(idx);
            }
            last_bin = idx;
        }
    }

    if active_bins > 0 {
        let noun = match icon {
            WeatherIconKind::LightSnow | WeatherIconKind::HeavySnow => "雪",
            WeatherIconKind::Sleet => "雨雪",
            WeatherIconKind::Hail => "冰雹",
            WeatherIconKind::ThunderRain => "雷雨",
            _ => "雨",
        };
        if first_bin == Some(0) && last_bin < 20 {
            return format!("{}分后{noun}渐停", (last_bin + 1) * 5);
        }
        if let Some(first) = first_bin
            && first > 0
        {
            return format!("{}分后转{noun}", first * 5);
        }
        return match icon {
            WeatherIconKind::HeavySnow => "两小时持续暴雪".into(),
            WeatherIconKind::LightSnow => format!("降雪持续{}分", active_bins * 5),
            WeatherIconKind::Sleet => "两小时持续雨雪".into(),
            WeatherIconKind::Hail => "警惕短时冰雹".into(),
            WeatherIconKind::ThunderRain => "雷阵雨持续".into(),
            WeatherIconKind::HeavyRain => "强降雨持续".into(),
            _ => format!("降雨持续{}分", active_bins * 5),
        };
    }

    // 无分钟级雷达回波时，按当前真实天气现象给出精准提示，不再千篇一律写“未来两小时无雨”
    match icon {
        WeatherIconKind::Hail => "警惕局地冰雹".into(),
        WeatherIconKind::ThunderRain => "短时局地雷雨".into(),
        WeatherIconKind::HeavyRain => "局地强降雨".into(),
        WeatherIconKind::LightRain => "短时阵性降雨".into(),
        WeatherIconKind::Sleet => "路面易结冰防滑".into(),
        WeatherIconKind::HeavySnow => "持续降雪注意防滑".into(),
        WeatherIconKind::LightSnow => "局地间歇性飘雪".into(),
        WeatherIconKind::Fog => "大雾低能见度".into(),
        WeatherIconKind::Haze => "空气扩散较差".into(),
        WeatherIconKind::SandDust => "沙尘扬沙注意防护".into(),
        WeatherIconKind::Wind => {
            if wind_scale >= 7 {
                format!("阵风{wind_scale}级注意防风")
            } else {
                "风力较大注意防风".into()
            }
        }
        WeatherIconKind::Cloudy => "云层较厚无降水".into(),
        WeatherIconKind::ClearNight | WeatherIconKind::PartlyCloudyNight => {
            "夜间静稳无降水".into()
        }
        WeatherIconKind::Sunny | WeatherIconKind::PartlyCloudy => {
            if condition.contains("霜") {
                "夜间低温防霜冻".into()
            } else {
                "未来两小时晴好".into()
            }
        }
    }
}

/// 根据具体气象现象动态选择主卡片右侧副指标（避免与下方 2×2 网格的“湿度”重复）
#[allow(clippy::too_many_arguments)]
pub fn derive_hero_sub_metric(
    icon: WeatherIconKind,
    precip_prob: Option<u8>,
    visibility_km: Option<f64>,
    uv_index: Option<u8>,
    pressure: Option<u16>,
    wind_scale: u8,
    feels_like: i32,
    temp_c: i32,
    sunset: Option<&str>,
) -> (String, String) {
    match icon {
        WeatherIconKind::Hail => ("对流".into(), "强".into()),
        WeatherIconKind::Sleet => {
            if let Some(p) = precip_prob {
                ("雨雪".into(), format!("{p}%"))
            } else {
                ("结冰".into(), "高风险".into())
            }
        }
        WeatherIconKind::LightSnow | WeatherIconKind::HeavySnow => {
            if let Some(p) = precip_prob {
                ("降雪".into(), format!("{p}%"))
            } else if feels_like < temp_c {
                ("风寒".into(), format!("{feels_like}°"))
            } else if let Some(vis) = visibility_km {
                ("能见度".into(), format_vis_km(vis))
            } else {
                ("气压".into(), format!("{}hPa", pressure.unwrap_or(1022)))
            }
        }
        WeatherIconKind::ThunderRain | WeatherIconKind::HeavyRain | WeatherIconKind::LightRain => {
            if let Some(p) = precip_prob {
                ("降雨".into(), format!("{p}%"))
            } else if let Some(vis) = visibility_km {
                ("能见度".into(), format_vis_km(vis))
            } else {
                ("气压".into(), format!("{}hPa", pressure.unwrap_or(1008)))
            }
        }
        WeatherIconKind::Fog | WeatherIconKind::Haze | WeatherIconKind::SandDust => {
            if let Some(vis) = visibility_km {
                ("能见度".into(), format_vis_km(vis))
            } else if icon == WeatherIconKind::SandDust {
                ("阵风".into(), format!("{}级", wind_scale.max(5)))
            } else {
                ("气压".into(), format!("{}hPa", pressure.unwrap_or(1015)))
            }
        }
        WeatherIconKind::Wind => {
            if wind_scale >= 5 {
                ("阵风".into(), format!("{wind_scale}级"))
            } else {
                ("气压".into(), format!("{}hPa", pressure.unwrap_or(1004)))
            }
        }
        WeatherIconKind::Sunny | WeatherIconKind::PartlyCloudy => {
            if let Some(uv) = uv_index {
                ("紫外线".into(), uv_to_desc_cn(uv).into())
            } else if let Some(vis) = visibility_km {
                ("能见度".into(), format_vis_km(vis))
            } else if let Some(ss) = sunset.filter(|s| !s.is_empty()) {
                ("日落".into(), ss.to_owned())
            } else {
                ("气压".into(), format!("{}hPa", pressure.unwrap_or(1018)))
            }
        }
        WeatherIconKind::ClearNight | WeatherIconKind::PartlyCloudyNight => {
            if let Some(vis) = visibility_km {
                ("能见度".into(), format_vis_km(vis))
            } else {
                ("气压".into(), format!("{}hPa", pressure.unwrap_or(1018)))
            }
        }
        WeatherIconKind::Cloudy => {
            if let Some(p) = pressure {
                ("气压".into(), format!("{p}hPa"))
            } else if let Some(ss) = sunset.filter(|s| !s.is_empty()) {
                ("日落".into(), ss.to_owned())
            } else {
                ("气压".into(), "1015hPa".into())
            }
        }
    }
}

fn format_vis_km(vis_km: f64) -> String {
    if vis_km < 1.0 {
        format!("{}M", (vis_km * 1000.0).round() as u32)
    } else if vis_km < 10.0 {
        format!("{vis_km:.1}KM")
    } else {
        format!("{}KM", vis_km.round() as u32)
    }
}

pub fn degree_to_compass_cn(deg: f64) -> &'static str {
    let d = deg.rem_euclid(360.0);
    if !(22.5..337.5).contains(&d) {
        "北风"
    } else if d < 67.5 {
        "东北风"
    } else if d < 112.5 {
        "东风"
    } else if d < 157.5 {
        "东南风"
    } else if d < 202.5 {
        "南风"
    } else if d < 247.5 {
        "西南风"
    } else if d < 292.5 {
        "西风"
    } else {
        "西北风"
    }
}

pub fn short_wind_dir_cn(raw: &str) -> String {
    if raw.contains("东北") {
        "东北风".into()
    } else if raw.contains("东南") {
        "东南风".into()
    } else if raw.contains("西北") {
        "西北风".into()
    } else if raw.contains("西南") {
        "西南风".into()
    } else if raw.contains("东") {
        "东风".into()
    } else if raw.contains("南") {
        "南风".into()
    } else if raw.contains("西") {
        "西风".into()
    } else if raw.contains("北") {
        "北风".into()
    } else {
        "微风".into()
    }
}

pub fn kmh_to_beaufort_scale(kmh: f64) -> u8 {
    match kmh.max(0.0) as u32 {
        0 => 0,
        1..=5 => 1,
        6..=11 => 2,
        12..=19 => 3,
        20..=28 => 4,
        29..=38 => 5,
        39..=49 => 6,
        50..=61 => 7,
        62..=74 => 8,
        75..=88 => 9,
        89..=102 => 10,
        103..=117 => 11,
        _ => 12,
    }
}

pub fn aqi_to_grade_cn(aqi: u16) -> &'static str {
    match aqi {
        0..=50 => "优",
        51..=100 => "良",
        101..=150 => "轻",
        151..=200 => "中",
        201..=300 => "重",
        _ => "严",
    }
}

pub fn uv_to_desc_cn(uv: u8) -> &'static str {
    match uv {
        0..=2 => "弱",
        3..=5 => "中",
        6..=7 => "强",
        _ => "极强",
    }
}

pub fn map_caiyun_alert_code(code: &str) -> Option<String> {
    if code.len() < 4 {
        return None;
    }
    let kind = match &code[0..2] {
        "01" => "台风",
        "02" => "暴雨",
        "03" => "暴雪",
        "04" => "寒潮",
        "05" => "大风",
        "06" => "沙尘",
        "07" => "高温",
        "08" => "干旱",
        "09" => "雷电",
        "10" => "冰雹",
        "11" => "霜冻",
        "12" => "大雾",
        "13" => "雾霾",
        "14" => "结冰",
        "15" => "火险",
        "16" => "雷风",
        _ => return None,
    };
    let level = match &code[2..4] {
        "01" => "蓝色",
        "02" => "黄色",
        "03" => "橙色",
        "04" => "红色",
        _ => "黄色",
    };
    Some(format!("{kind}{level}预警"))
}

pub fn extract_short_alert_title(title: &str) -> String {
    if let Some(pos) = title.find("发布") {
        let sub = &title[pos + "发布".len()..];
        let clean = sub
            .split('[')
            .next()
            .unwrap_or(sub)
            .trim_end_matches("信号");
        clean.chars().take(6).collect()
    } else {
        title.chars().take(6).collect()
    }
}

pub fn extract_hour_label(dt: &str) -> String {
    if let Some(t_pos) = dt.find('T') {
        let hr: String = dt[t_pos + 1..].chars().take(2).collect();
        return format!("{hr}H");
    }
    if let Some(sp) = dt.split_whitespace().nth(1) {
        let hr: String = sp.chars().take(2).collect();
        return format!("{hr}H");
    }
    "12H".to_owned()
}

pub fn format_day_cn_and_date(date_raw: &str, idx: usize, tz_offset_seconds: i32) -> (String, String) {
    let clean_d: String = date_raw.chars().take(10).collect();
    if let Ok(nd) = NaiveDate::parse_from_str(&clean_d, "%Y-%m-%d") {
        let mm_dd = format!("{:02}/{:02}", nd.month(), nd.day());
        let day_cn = match idx {
            0 => "今天".to_owned(),
            1 => "明天".to_owned(),
            _ => {
                const WKS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
                WKS[nd.weekday().num_days_from_monday() as usize].to_owned()
            }
        };
        (day_cn, mm_dd)
    } else {
        let now_sec = current_unix_epoch() + (idx as i64) * 86_400;
        let (day_cn, mm_dd) = if let Some(dt) = DateTime::from_timestamp(now_sec, 0) {
            let tz = FixedOffset::east_opt(tz_offset_seconds)
                .unwrap_or_else(|| FixedOffset::east_opt(8 * 3600).unwrap());
            let local = dt.with_timezone(&tz);
            let mm_dd = format!("{:02}/{:02}", local.month(), local.day());
            let day_cn = match idx {
                0 => "今天".to_owned(),
                1 => "明天".to_owned(),
                _ => {
                    const WKS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
                    WKS[local.weekday().num_days_from_monday() as usize].to_owned()
                }
            };
            (day_cn, mm_dd)
        } else {
            let day_cn = match idx {
                0 => "今天",
                1 => "明天",
                2 => "周一",
                3 => "周二",
                _ => "周三",
            };
            (day_cn.to_owned(), format!("{:02}", idx))
        };
        (day_cn, mm_dd)
    }
}

pub fn default_hourly_curve(base: i32) -> Vec<(String, i32)> {
    vec![
        ("09H".into(), base - 1),
        ("13H".into(), base + 3),
        ("17H".into(), base + 1),
        ("21H".into(), base - 2),
        ("01H".into(), base - 4),
    ]
}

pub fn default_daily_forecast(
    low: i32,
    high: i32,
    cond: &str,
    tz_offset_seconds: i32,
) -> Vec<DailyForecastItem> {
    let short_c = short_two_char_cond(cond).to_owned();
    let ic = map_chinese_condition_icon(&short_c);
    let mut items = Vec::new();
    for idx in 0..4 {
        let (day_cn, mm_dd) = format_day_cn_and_date("", idx, tz_offset_seconds);
        let cur_low = low
            + match idx {
                1 => -1,
                2 => 0,
                3 => -2,
                _ => 0,
            };
        let cur_high = high
            + match idx {
                1 => 1,
                2 => 2,
                3 => 0,
                _ => 0,
            };
        let (c_name, c_icon) = if idx == 0 {
            (short_c.clone(), ic)
        } else if idx == 1 {
            ("多云".to_owned(), WeatherIconKind::PartlyCloudy)
        } else {
            ("晴朗".to_owned(), WeatherIconKind::Sunny)
        };
        items.push(DailyForecastItem {
            day_cn,
            date: mm_dd,
            icon: c_icon,
            cond: c_name,
            aqi_tag: "优".into(),
            low: cur_low,
            high: cur_high,
            wind_cn: "东南".into(),
            wind_scale: 2,
        });
    }
    items
}

pub fn format_tz_yyyy_mm_dd_hh(epoch_secs: i64, tz_offset_seconds: i32) -> String {
    if let Some(dt) = DateTime::from_timestamp(epoch_secs, 0) {
        let tz = FixedOffset::east_opt(tz_offset_seconds)
            .unwrap_or_else(|| FixedOffset::east_opt(8 * 3600).unwrap());
        let local = dt.with_timezone(&tz);
        return format!(
            "{:04}-{:02}-{:02}T{:02}",
            local.year(),
            local.month(),
            local.day(),
            local.hour()
        );
    }
    String::new()
}

pub fn format_tz_hhmm(epoch_secs: i64, tz_offset_seconds: i32) -> String {
    let local = epoch_secs + i64::from(tz_offset_seconds);
    let secs_of_day = local.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    format!("{hour:02}:{minute:02}")
}

pub fn current_unix_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 根据本地时间 (`HH:MM`) 与日出/日落时间，将夜间晴天/多云自动切换为月牙夜间图标
/// （兼容中央气象台、中国天气网、墨迹网页等不提供 `is_day` 字段的信源）
pub fn apply_day_night_icon(
    icon: WeatherIconKind,
    hhmm: &str,
    sunrise: Option<&str>,
    sunset: Option<&str>,
) -> WeatherIconKind {
    let parse_mins = |s: &str| -> Option<u16> {
        let (h, m) = s.trim().split_once(':')?;
        let hh = h.parse::<u16>().ok()?;
        let mm = m.get(..2).unwrap_or(m).parse::<u16>().ok()?;
        if hh <= 23 && mm <= 59 {
            Some(hh * 60 + mm)
        } else {
            None
        }
    };
    let Some(now_m) = parse_mins(hhmm) else {
        return icon;
    };
    let sr_m = sunrise.and_then(parse_mins).unwrap_or(6 * 60);
    let ss_m = sunset.and_then(parse_mins).unwrap_or(18 * 60 + 30);
    let is_night = now_m < sr_m || now_m >= ss_m;
    if !is_night {
        return icon;
    }
    match icon {
        WeatherIconKind::Sunny => WeatherIconKind::ClearNight,
        WeatherIconKind::PartlyCloudy => WeatherIconKind::PartlyCloudyNight,
        other => other,
    }
}
