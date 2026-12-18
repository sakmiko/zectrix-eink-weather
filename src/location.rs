use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// 内置全国 88 个核心城市与区县级地址簿 JSON（编译期直接内嵌 weather_locations.json，消除 1470 行重复定义）
pub const BUILTIN_LOCATIONS_JSON: &str = include_str!("../weather_locations.json");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocationEntry {
    pub province: String,
    pub city: String,
    pub district: String,
    pub lon: f64,
    pub lat: f64,
    pub nmc_station_id: String,
    pub nmc_path: String,
    pub weather_cn_code: String,
    pub moji_slug: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Deserialize)]
struct LocationCatalogFile {
    locations: Vec<LocationEntry>,
}

/// 加载结构化地址簿（优先合并外部 `weather_locations.json`，缺失或新增项自动与内置地址簿互补）
static BUILTIN_CATALOG: OnceLock<Vec<LocationEntry>> = OnceLock::new();

fn builtin_location_catalog() -> &'static [LocationEntry] {
    BUILTIN_CATALOG.get_or_init(|| {
        serde_json::from_str::<LocationCatalogFile>(BUILTIN_LOCATIONS_JSON)
            .map(|f| f.locations)
            .unwrap_or_default()
    })
}

pub fn load_location_catalog(custom_file: Option<&str>) -> Vec<LocationEntry> {
    let mut list: Vec<LocationEntry> = builtin_location_catalog().to_vec();

    let candidate_paths: Vec<&str> = match custom_file {
        Some(p) if !p.trim().is_empty() => vec![p],
        _ => vec!["weather_locations.json", "/etc/zectrix-weather/weather_locations.json"],
    };

    for path_str in candidate_paths {
        if Path::new(path_str).exists()
            && let Ok(raw) = fs::read_to_string(path_str)
            && let Ok(parsed) = serde_json::from_str::<LocationCatalogFile>(&raw)
        {
            for ext in parsed.locations {
                if let Some(pos) = list.iter().position(|x| {
                    x.city == ext.city && x.district == ext.district
                }) {
                    list[pos] = ext;
                } else {
                    list.push(ext);
                }
            }
            break;
        }
    }

    list
}

/// 检索地址簿（支持按省份、城市、区县、地标别名、站号模糊查询）
pub fn search_locations(keyword: &str, custom_file: Option<&str>) -> Vec<LocationEntry> {
    let catalog = load_location_catalog(custom_file);
    let q = keyword.trim().to_ascii_lowercase();
    if q.is_empty() {
        return catalog;
    }
    catalog
        .into_iter()
        .filter(|e| {
            e.province.to_ascii_lowercase().contains(&q)
                || e.city.to_ascii_lowercase().contains(&q)
                || e.district.to_ascii_lowercase().contains(&q)
                || e.nmc_station_id.contains(&q)
                || e.weather_cn_code.contains(&q)
                || e.aliases
                    .iter()
                    .any(|a| a.to_ascii_lowercase().contains(&q))
        })
        .collect()
}

/// 三级地理位置解析器：
/// 1. 经纬度直接定位（如 `"116.298,39.9599"` 或 `WEATHER_LON`+`WEATHER_LAT`）：匹配最近区县站点，保留用户精确经纬度；
/// 2. 城市+区县组合定位（如 `"北京·海淀区"` / `"上海徐汇"` / `"深圳市南山区"`）；
/// 3. 单一区县/地标商圈名定位（如 `"中关村"` / `"陆家嘴"` / `"昆山"` / `"光谷"`）。
pub fn resolve_location_query(
    query: &str,
    explicit_district: Option<&str>,
    explicit_lon: Option<f64>,
    explicit_lat: Option<f64>,
    custom_file: Option<&str>,
) -> LocationEntry {
    let catalog = load_location_catalog(custom_file);
    let trimmed = query.trim();

    if let (Some(lon), Some(lat)) = (explicit_lon, explicit_lat) {
        let (lon, lat) = normalize_china_lon_lat(lon, lat);
        if let Some(mut nearest) = find_nearest_location(&catalog, lon, lat) {
            nearest.lon = lon;
            nearest.lat = lat;
            return nearest;
        }
    }

    if let Some((a, b)) = parse_coord_pair_str(trimmed) {
        let (lon, lat) = normalize_china_lon_lat(a, b);
        if let Some(mut nearest) = find_nearest_location(&catalog, lon, lat) {
            nearest.lon = lon;
            nearest.lat = lat;
            return nearest;
        }
    }

    let combined = match explicit_district {
        Some(d) if !d.trim().is_empty() => format!("{trimmed} {}", d.trim()),
        _ => trimmed.to_owned(),
    };

    if let Some(matched) = match_best_location_by_text(&catalog, &combined, explicit_district) {
        return matched;
    }

    if let Some(mut fallback) = catalog.into_iter().next() {
        if !trimmed.is_empty() {
            fallback.city = trimmed.chars().take(4).collect();
            fallback.district = explicit_district.unwrap_or("").chars().take(4).collect();
        }
        return fallback;
    }

    LocationEntry {
        province: "北京市".into(),
        city: "北京".into(),
        district: "海淀区".into(),
        lon: 116.2980,
        lat: 39.9599,
        nmc_station_id: "54399".into(),
        nmc_path: "ABJ/haidian".into(),
        weather_cn_code: "101010200".into(),
        moji_slug: "beijing/haidian-district".into(),
        aliases: vec![],
    }
}

fn parse_coord_pair_str(s: &str) -> Option<(f64, f64)> {
    let clean = s
        .trim()
        .trim_start_matches(['(', '['])
        .trim_end_matches([')', ']']);
    let parts: Vec<&str> = clean
        .split([',', '，', ';', ' '])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 2 {
        return None;
    }
    let a = parts[0].parse::<f64>().ok()?;
    let b = parts[1].parse::<f64>().ok()?;
    if a.abs() <= 180.0 && b.abs() <= 180.0 {
        Some((a, b))
    } else {
        None
    }
}

pub fn normalize_china_lon_lat(a: f64, b: f64) -> (f64, f64) {
    if (3.0..=56.0).contains(&a) && (72.0..=136.0).contains(&b) {
        (b, a)
    } else {
        (a, b)
    }
}

pub fn find_nearest_location(catalog: &[LocationEntry], lon: f64, lat: f64) -> Option<LocationEntry> {
    catalog
        .iter()
        .min_by(|a, b| {
            let da = haversine_km(lon, lat, a.lon, a.lat);
            let db = haversine_km(lon, lat, b.lon, b.lat);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .cloned()
}

pub fn haversine_km(lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> f64 {
    let r = 6371.0_f64;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    r * c
}

fn clean_region_token(s: &str) -> String {
    s.trim()
        .to_ascii_lowercase()
        .replace(['·', ' ', ',', '，', '-', '_', '/', '省', '市'], "")
}

fn match_best_location_by_text(
    catalog: &[LocationEntry],
    raw_query: &str,
    explicit_district: Option<&str>,
) -> Option<LocationEntry> {
    let q_norm = clean_region_token(raw_query);
    if q_norm.is_empty() {
        return None;
    }
    let dist_norm = explicit_district.map(clean_region_token).unwrap_or_default();

    let mut best_score = 0_i32;
    let mut best_entry: Option<&LocationEntry> = None;

    for entry in catalog {
        let city_n = clean_region_token(&entry.city);
        let dist_n = clean_region_token(&entry.district);
        let dist_short = dist_n
            .trim_end_matches("新区")
            .trim_end_matches("区")
            .trim_end_matches("县");
        let full_cd = format!("{city_n}{dist_n}");
        let full_cds = format!("{city_n}{dist_short}");

        let mut score = 0_i32;
        if q_norm == full_cd || q_norm == full_cds {
            score = 120;
        } else if !dist_n.is_empty() && (q_norm == dist_n || q_norm == dist_short) {
            score = 105;
        } else if entry.aliases.iter().any(|a| clean_region_token(a) == q_norm) {
            score = 110;
        } else if !dist_short.is_empty()
            && q_norm.contains(&city_n)
            && q_norm.contains(dist_short)
        {
            score = 95;
        } else if !dist_norm.is_empty()
            && q_norm.contains(&city_n)
            && (dist_n.contains(&dist_norm) || dist_norm.contains(dist_short))
        {
            score = 92;
        } else if entry
            .aliases
            .iter()
            .any(|a| {
                let an = clean_region_token(a);
                !an.is_empty() && q_norm.contains(&an)
            })
        {
            score = 80;
        } else if !dist_short.is_empty() && dist_short.chars().count() >= 2 && q_norm.contains(dist_short) {
            score = 75;
        } else if q_norm == city_n || q_norm.contains(&city_n) {
            score = 60;
        }

        if score > best_score {
            best_score = score;
            best_entry = Some(entry);
        }
    }

    best_entry.cloned()
}

pub fn lookup_city_defaults_with_file(
    city: &str,
    city_map_file: Option<&str>,
) -> (String, f64, f64, String) {
    let loc = resolve_location_query(city, None, None, None, city_map_file);
    (loc.nmc_station_id, loc.lon, loc.lat, loc.weather_cn_code)
}

pub fn lookup_china_city_defaults(city: &str) -> (&'static str, f64, f64, &'static str) {
    let clean = city.trim().trim_end_matches('市');
    match clean {
        "北京" => ("54511", 116.2980, 39.9599, "101010200"),
        "上海" => ("58367", 121.4365, 31.1885, "101021200"),
        "广州" => ("59287", 113.3613, 23.1247, "101280109"),
        "深圳" => ("59493", 113.9304, 22.5333, "101280604"),
        "杭州" => ("58457", 120.1298, 30.2595, "101210113"),
        "成都" => ("56294", 104.0430, 30.6423, "101270119"),
        "武汉" => ("57494", 114.2709, 30.6015, "101200108"),
        "南京" => ("58238", 118.7977, 32.0486, "101190108"),
        "西安" => ("57036", 108.9487, 34.2226, "101110113"),
        "哈尔滨" => ("50953", 126.6687, 45.7599, "101050115"),
        _ => ("54511", 116.2980, 39.9599, "101010200"),
    }
}
