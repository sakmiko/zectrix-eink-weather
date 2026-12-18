use std::convert::Infallible;

use embedded_graphics::geometry::{OriginDimensions, Size};
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::{DrawTarget, Pixel, Point};
use sha2::{Digest, Sha256};
use u8g2_fonts::FontRenderer;
use u8g2_fonts::fonts::{u8g2_font_wqy13_t_gb2312, u8g2_font_wqy15_t_gb2312};
use u8g2_fonts::types::{FontColor, HorizontalAlignment, VerticalPosition};

use crate::icons::{hero_weather_icon_52, mini_weather_icon_24};
use crate::model::{
    DISPLAY_HEIGHT, DISPLAY_WIDTH, DailyForecastItem, MonochromeFrame, PublishDecision,
    WeatherIconKind, WeatherRenderConfig, WeatherRenderError, WeatherRenderOutput, WeatherSnapshot,
};

#[derive(Clone, Copy, Eq, PartialEq)]
enum TextAlign {
    Left,
    Center,
    Right,
}

struct FontSet {
    cjk15: FontRenderer,
    cjk13: FontRenderer,
}

impl FontSet {
    fn new() -> Self {
        Self {
            cjk15: FontRenderer::new::<u8g2_font_wqy15_t_gb2312>(),
            cjk13: FontRenderer::new::<u8g2_font_wqy13_t_gb2312>(),
        }
    }

    fn measure_16(&self, text: &str, gap: i32) -> i32 {
        measure_u8g2_width(&self.cjk15, text) + gap
    }

    fn measure_12(&self, text: &str, gap: i32) -> i32 {
        measure_u8g2_width(&self.cjk13, text) + gap
    }

    fn draw_16(
        &self,
        disp: &mut FrameDisplay,
        text: &str,
        x: i32,
        y: i32,
        on: bool,
        align: TextAlign,
        gap: i32,
    ) -> i32 {
        draw_u8g2_aligned(&self.cjk15, text, x, y + 14, to_u8g2_align(align), on, disp);
        measure_u8g2_width(&self.cjk15, text) + gap
    }

    fn draw_12(
        &self,
        disp: &mut FrameDisplay,
        text: &str,
        x: i32,
        y: i32,
        on: bool,
        align: TextAlign,
        gap: i32,
    ) -> i32 {
        draw_u8g2_aligned(&self.cjk13, text, x, y + 11, to_u8g2_align(align), on, disp);
        measure_u8g2_width(&self.cjk13, text) + gap
    }
}

pub fn render_weather_dashboard(
    snapshot: WeatherSnapshot,
    config: WeatherRenderConfig,
) -> Result<WeatherRenderOutput, WeatherRenderError> {
    let (pixels, visible_text) = draw_gallery_weather_station(&snapshot, &config);
    let sha256 = format!("{:x}", Sha256::digest(&pixels));
    let publish_decision = if config.previous_frame_hash.as_deref() == Some(&sha256) {
        PublishDecision::Unchanged
    } else {
        PublishDecision::Publish
    };

    Ok(WeatherRenderOutput {
        snapshot,
        frame: MonochromeFrame {
            width: DISPLAY_WIDTH,
            height: DISPLAY_HEIGHT,
            pixels,
            sha256,
        },
        visible_text,
        publish_decision,
    })
}

/// V4「画廊级高对比分栏卡片风 (Gallery Card HUD)」渲染引擎：
/// - 统一复用 FontSet 实例与 `cfg.margin_px` 边距，彻底移除 740 行废弃手工字模死代码
/// - 支持 16 种细粒度天气 52×52 主插画与 24×24 预报小图标
/// - 短临状态胶囊支持降雨/降雪/雷暴/冰雹/大雾/雾霾/沙尘/大风差异化高亮
fn draw_gallery_weather_station(
    scene: &WeatherSnapshot,
    cfg: &WeatherRenderConfig,
) -> (Vec<u8>, Vec<String>) {
    let mut disp = FrameDisplay::new();
    let fonts = FontSet::new();
    let mut visible = Vec::new();
    let m = cfg.margin_px;
    let full_w = (DISPLAY_WIDTH as i32 - 2 * m) as u32;

    // =========================================================================
    // ZONE 1: TOP INVERTED MASTHEAD CARD (X: m..400-m, Y: 4..32, H: 28px)
    // =========================================================================
    if cfg.invert_masthead {
        disp.fill_rect(m, 4, full_w, 28, true);
        for (cx, cy) in [
            (m, 4),
            (m + full_w as i32 - 1, 4),
            (m, 31),
            (m + full_w as i32 - 1, 31),
        ] {
            disp.draw_pixel(cx, cy, false);
        }
    } else {
        disp.draw_chamfer_card(m, 4, full_w, 28, cfg.card_border_px, 0);
    }
    let mast_fg = !cfg.invert_masthead;

    // Left Stamp Pill: [ 气象站 ]
    let bw = (fonts.measure_12(&cfg.header_badge, 1) + 10).max(40) as u32;
    disp.draw_pill(m + 4, 8, bw, 20, true, cfg.invert_masthead);
    fonts.draw_12(
        &mut disp,
        &cfg.header_badge,
        m + 4 + (bw as i32) / 2,
        12,
        !mast_fg,
        TextAlign::Center,
        1,
    );

    // Right Timestamp + Alert/AQI Pill (先绘制右侧以获取精确左边界，防止超长地名与预警胶囊碰撞)
    let time_str = format!("{} P{}", scene.updated_at, scene.page_id);
    let time_w = (time_str.len() as i32) * 6;
    draw_micro_5x7(&mut disp, &time_str, 396 - m, 15, mast_fg, 1, TextAlign::Right);
    let sep_x = 396 - m - time_w - 6;
    disp.fill_rect(sep_x, 10, 1, 16, mast_fg);

    let right_pill_x = if let Some(alert_text) = scene.alert.as_deref() {
        let al_txt = format!("! {alert_text}");
        let al_w = (fonts.measure_12(&al_txt, 1) + 10) as u32;
        let al_x = sep_x - 6 - (al_w as i32);
        disp.draw_pill(al_x, 8, al_w, 20, true, cfg.invert_masthead);
        fonts.draw_12(
            &mut disp,
            &al_txt,
            al_x + (al_w as i32) / 2,
            12,
            !mast_fg,
            TextAlign::Center,
            1,
        );
        visible.push(alert_text.to_owned());
        al_x
    } else {
        let aq_txt = format!("{} {}", scene.aqi_badge, scene.aqi);
        let aq_w = (fonts.measure_12(&aq_txt, 1) + 10) as u32;
        let aq_x = sep_x - 6 - (aq_w as i32);
        disp.draw_pill(aq_x, 9, aq_w, 18, false, cfg.invert_masthead);
        fonts.draw_12(
            &mut disp,
            &aq_txt,
            aq_x + (aq_w as i32) / 2,
            12,
            mast_fg,
            TextAlign::Center,
            1,
        );
        aq_x
    };

    // 16x16 City & District Title（按剩余宽度自动裁切，确保绝不撞上右侧预警/AQI 胶囊）
    let cx_loc = m + 4 + (bw as i32) + 8;
    let max_loc_w = (right_pill_x - cx_loc - 6).max(32);
    let city_fit = truncate_to_width(&scene.city, max_loc_w, |s| fonts.measure_16(s, 2));
    let w_city = fonts.draw_16(&mut disp, &city_fit, cx_loc, 10, mast_fg, TextAlign::Left, 2);
    if !scene.district.is_empty() && scene.district != scene.city {
        let dot_x = cx_loc + w_city + 5;
        let dist_x = dot_x + 7;
        let rem_w = right_pill_x - dist_x - 6;
        if rem_w >= 16 {
            let dist_fit = truncate_to_width(&scene.district, rem_w, |s| fonts.measure_16(s, 2));
            if !dist_fit.is_empty() {
                disp.fill_rect(dot_x, 17, 2, 2, mast_fg);
                fonts.draw_16(
                    &mut disp,
                    &dist_fit,
                    dist_x,
                    10,
                    mast_fg,
                    TextAlign::Left,
                    2,
                );
            }
        }
        visible.push(format!("{} · {}", scene.city, scene.district));
    } else {
        visible.push(scene.city.clone());
    }

    // =========================================================================
    // ZONE 2: MIDDLE SPLIT DECK (Y: 37..193, H: 156px)
    // =========================================================================
    let split_gap = 6_i32;
    let left_x = m;
    let left_w = ((full_w as i32 - split_gap) / 2 - 4).max(182);
    let right_x = left_x + left_w + split_gap;
    let right_w = full_w as i32 - left_w - split_gap;

    // --- Left Card: Live Weather Hero ---
    disp.draw_chamfer_card(
        left_x,
        37,
        left_w as u32,
        156,
        cfg.card_border_px,
        cfg.card_shadow_px,
    );

    // 52x52 Pixel-Art Hero Weather Illustration
    draw_hero_weather_icon_52(&mut disp, scene.hero_icon, left_x + 10, 46);

    // Hero Temperature
    let t_str = scene.temp_c.to_string();
    let (dw_t, dh_t, dt_t, gap_t) = if t_str.len() <= 2 {
        (22_u32, 38_u32, 5_u32, 4_i32)
    } else {
        (16_u32, 38_u32, 4_u32, 3_i32)
    };
    let temp_x = left_x + 70;
    let tw_num = measure_hero_temp_width(&t_str, dw_t, gap_t);
    draw_hero_temp_str(
        &mut disp,
        &t_str,
        temp_x,
        46,
        dw_t,
        dh_t,
        dt_t,
        gap_t,
        cfg.hero_temp_shadow,
    );
    let ux = temp_x + tw_num + 5;
    let range_str = format!("{}~{}°", scene.low_c, scene.high_c);
    draw_str_7x11(&mut disp, "°C", ux, 48, true, 1, TextAlign::Left);
    // 若极端低温区间字符较长（如 -19~-10°），自动切换 5x7 防止碰触右边框
    let range_w = measure_str_7x11(&range_str, 1);
    if ux + range_w <= left_x + left_w - 4 {
        draw_str_7x11(&mut disp, &range_str, ux, 70, true, 1, TextAlign::Left);
    } else {
        let compact_range = format!("{}~{}", scene.low_c, scene.high_c);
        draw_micro_5x7(&mut disp, &compact_range, ux, 72, true, 1, TextAlign::Left);
    }
    visible.push(format!("{}°C", scene.temp_c));

    // 16x16 Primary Condition Title + Phenomenon-Aware Sub-metric at Y: 100
    fonts.draw_16(
        &mut disp,
        &scene.condition,
        left_x + 12,
        100,
        true,
        TextAlign::Left,
        2,
    );
    visible.push(scene.condition.clone());
    let sub_str = format!("{} {}", scene.hero_sub_cn, scene.hero_sub_val);
    fonts.draw_12(
        &mut disp,
        &sub_str,
        left_x + left_w - 10,
        102,
        true,
        TextAlign::Right,
        1,
    );

    // Horizontal Divider + 2x2 Spacious Telemetry Grid (Y: 122..189)
    let mid_x = left_x + left_w / 2;
    disp.fill_rect(left_x + 8, 122, (left_w - 16) as u32, 1, true);
    disp.draw_dotted_vline(mid_x, 126, 186, 2);
    disp.draw_dotted_hline(left_x + 8, left_x + left_w - 8, 156, 2);
    disp.draw_crosshair(mid_x, 156, 2);

    // Cell (0,0): 体感 16°C
    fonts.draw_12(&mut disp, &cfg.label_feels_like, left_x + 10, 134, true, TextAlign::Left, 1);
    draw_str_7x11(
        &mut disp,
        &format!("{}°C", scene.feels_like),
        mid_x - 8,
        135,
        true,
        1,
        TextAlign::Right,
    );

    // Cell (0,1): 湿度 78%
    fonts.draw_12(&mut disp, &cfg.label_humidity, mid_x + 8, 134, true, TextAlign::Left, 1);
    draw_str_7x11(
        &mut disp,
        &format!("{}%", scene.humidity),
        left_x + left_w - 10,
        135,
        true,
        1,
        TextAlign::Right,
    );

    // Cell (1,0): 东南风 3级
    fonts.draw_12(&mut disp, &scene.wind_dir, left_x + 10, 166, true, TextAlign::Left, 1);
    fonts.draw_12(&mut disp, "级", mid_x - 8, 166, true, TextAlign::Right, 1);
    draw_str_7x11(
        &mut disp,
        &scene.wind_scale.to_string(),
        mid_x - 22,
        167,
        true,
        1,
        TextAlign::Right,
    );

    // Cell (1,1): 空气 [优] 28
    fonts.draw_12(&mut disp, &cfg.label_aqi, mid_x + 8, 166, true, TextAlign::Left, 1);
    disp.draw_pill(mid_x + 38, 164, 18, 16, true, false);
    fonts.draw_12(&mut disp, &scene.aqi_grade, mid_x + 47, 166, false, TextAlign::Center, 0);
    draw_str_7x11(
        &mut disp,
        &scene.aqi.to_string(),
        left_x + left_w - 10,
        167,
        true,
        1,
        TextAlign::Right,
    );

    // --- Right Card: 24H Trend & Phenomenon Radar ---
    disp.draw_chamfer_card(
        right_x,
        37,
        right_w as u32,
        156,
        cfg.card_border_px,
        cfg.card_shadow_px,
    );
    disp.fill_rect(right_x + 2, 62, (right_w - 4) as u32, 1, true);

    disp.draw_pill(right_x + 8, 43, 28, 15, true, false);
    draw_micro_5x7(&mut disp, &cfg.trend_badge, right_x + 22, 47, false, 1, TextAlign::Center);
    fonts.draw_12(&mut disp, &cfg.trend_title, right_x + 40, 45, true, TextAlign::Left, 2);

    let rad_w = (fonts.measure_12(&scene.radar_summary, 1) + 10) as u32;
    let has_precip = scene.minute_bars.iter().any(|&b| b > 0.05);
    let highlight_pill = has_precip || scene.hero_icon.is_notable_alert_weather();
    let rad_right = right_x + right_w - 8;
    let rad_x = rad_right - (rad_w as i32);
    disp.draw_pill(rad_x, 42, rad_w, 17, highlight_pill, false);
    fonts.draw_12(
        &mut disp,
        &scene.radar_summary,
        rad_right - (rad_w as i32) / 2,
        45,
        !highlight_pill,
        TextAlign::Center,
        1,
    );
    visible.push(scene.radar_summary.clone());

    // Spacious 5-Point Curve Area
    let c_x0 = right_x + 14;
    let c_y0 = 82_i32;
    let c_w = right_w - 28;
    let c_h = 82_i32;
    let base_y = c_y0 + c_h;
    disp.fill_rect(c_x0, base_y, c_w as u32, 1, true);
    disp.draw_dotted_hline(c_x0, c_x0 + c_w, c_y0 + c_h / 2, 3);

    let max_pts = cfg.hourly_points.clamp(3, 7);
    let h_slice: Vec<&(String, i32)> = scene.hourly_points.iter().take(max_pts).collect();
    if h_slice.len() >= 2 {
        let t_min = h_slice.iter().map(|p| p.1).min().unwrap_or(0) - 1;
        let t_max = h_slice.iter().map(|p| p.1).max().unwrap_or(30) + 1;
        let t_span = (t_max - t_min).max(1) as f32;
        let usable_w = (c_w - 26).max(60);
        let step_x = usable_w / ((h_slice.len() as i32) - 1).max(1);

        // 当存在分钟级降水/降雪雷达柱时，抬高温度曲线底边，让曲线与底部雷达柱严格分层不互遮
        let curve_bottom_pad = if has_precip { 24 } else { 10 };
        let curve_avail_h = (c_h - curve_bottom_pad - 12).max(28);
        let fill_bottom_y = if has_precip { base_y - 16 } else { base_y };

        let mut nodes = Vec::with_capacity(h_slice.len());
        for (i, (h_lbl, tv)) in h_slice.iter().enumerate() {
            let px = c_x0 + 13 + (i as i32) * step_x;
            let ratio = ((*tv - t_min) as f32) / t_span;
            let py = base_y - curve_bottom_pad - (ratio * (curve_avail_h as f32)).round() as i32;
            nodes.push((px, py, h_lbl.as_str(), *tv));
        }

        for i in 0..(nodes.len() - 1) {
            let (x1, y1, _, _) = nodes[i];
            let (x2, y2, _, _) = nodes[i + 1];
            let dx = (x2 - x1).max(1);
            for x_cur in x1..=x2 {
                let y_top = y1 + ((x_cur - x1) * (y2 - y1)) / dx;
                for y_cur in (y_top + 3)..fill_bottom_y {
                    if x_cur.rem_euclid(2) == 0 && y_cur.rem_euclid(2) == 0 {
                        disp.draw_pixel(x_cur, y_cur, true);
                    }
                }
            }
        }

        if has_precip {
            for (idx_b, &bval) in scene.minute_bars.iter().enumerate() {
                if bval > 0.02 {
                    let bx = c_x0 + 6 + (idx_b as i32) * 6;
                    let bh = ((bval * 14.0).round() as i32).max(2);
                    if scene.hero_icon.is_snow() {
                        // 降雪采用网点条柱与降雨实心柱作细微视觉区分
                        disp.fill_rect(bx, base_y - bh, 3, bh as u32, true);
                        for y_dot in (base_y - bh + 1..base_y).step_by(2) {
                            disp.draw_pixel(bx + 1, y_dot, false);
                        }
                    } else {
                        disp.fill_rect(bx, base_y - bh, 3, bh as u32, true);
                    }
                }
            }
        }

        for i in 0..(nodes.len() - 1) {
            disp.draw_line(nodes[i].0, nodes[i].1, nodes[i + 1].0, nodes[i + 1].1, 2, true);
        }

        for (px, py, h_lbl, tv) in nodes {
            disp.fill_rect(px - 3, py - 3, 7, 7, false);
            disp.stroke_rect(px - 2, py - 2, 5, 5, 1, true);
            disp.draw_pixel(px, py, true);

            let lbl_s = format!("{tv}°");
            let lw = measure_str_7x11(&lbl_s, 1);
            let lx = px - lw / 2;
            let ly = py - 15;
            disp.fill_rect(lx - 1, ly - 1, (lw + 2) as u32, 13, false);
            draw_str_7x11(&mut disp, &lbl_s, px, ly, true, 1, TextAlign::Center);

            disp.fill_rect(px, base_y + 1, 1, 3, true);
            let tm_clean = if h_lbl.ends_with('H') {
                format!("{}:00", h_lbl.trim_end_matches('H'))
            } else {
                h_lbl.to_owned()
            };
            draw_micro_5x7(&mut disp, &tm_clean, px, base_y + 6, true, 1, TextAlign::Center);
        }
    }

    // =========================================================================
    // ZONE 3: BOTTOM 4-DAY FORECAST GALLERY CARDS (Y: 199..294, H: 95px)
    // =========================================================================
    let f_days: Vec<&DailyForecastItem> = scene
        .daily_forecast
        .iter()
        .take(cfg.forecast_days.clamp(3, 5))
        .collect();
    let g_min = f_days.iter().map(|d| d.low).min().unwrap_or(0);
    let g_max = f_days.iter().map(|d| d.high).max().unwrap_or(30);
    let g_span = (g_max - g_min).max(1) as f32;

    let card_count = f_days.len().max(1) as i32;
    let card_gap = 6_i32;
    let total_cards_w = full_w as i32 - 2;
    let card_w = (total_cards_w - (card_count - 1) * card_gap) / card_count;
    let card_h = 95_u32;

    for (idx, d) in f_days.iter().enumerate() {
        let cx = m + (idx as i32) * (card_w + card_gap);
        let cy = 199_i32;
        disp.draw_chamfer_card(
            cx,
            cy,
            card_w as u32,
            card_h,
            cfg.card_border_px,
            cfg.card_shadow_px,
        );

        // 1. Card Header
        let inv_hdr = idx == 0 && cfg.invert_today_header;
        if inv_hdr {
            disp.fill_rect(cx + 2, cy + 2, (card_w - 4) as u32, 20, true);
        } else {
            disp.fill_rect(cx + 2, cy + 21, (card_w - 4) as u32, 1, true);
        }
        fonts.draw_12(&mut disp, &d.day_cn, cx + 8, cy + 6, !inv_hdr, TextAlign::Left, 1);
        draw_micro_5x7(
            &mut disp,
            &d.date,
            cx + card_w - 8,
            cy + 9,
            !inv_hdr,
            1,
            TextAlign::Right,
        );

        // 2. 24x24 Bespoke Pixel-Art Weather Icon + 16x16 Condition Name
        draw_mini_weather_icon_24(&mut disp, d.icon, cx + 9, cy + 27);
        fonts.draw_16(&mut disp, &d.cond, cx + 41, cy + 31, true, TextAlign::Left, 2);

        // 3. Low ~ High Range + Floating Pill Bar
        draw_str_7x11(
            &mut disp,
            &format!("{}°", d.low),
            cx + 9,
            cy + 58,
            true,
            1,
            TextAlign::Left,
        );
        draw_str_7x11(&mut disp, "~", cx + card_w / 2, cy + 58, true, 1, TextAlign::Center);
        draw_str_7x11(
            &mut disp,
            &format!("{}°", d.high),
            cx + card_w - 9,
            cy + 58,
            true,
            1,
            TextAlign::Right,
        );

        let bx = cx + 9;
        let bw_bar = (card_w - 18) as u32;
        let by = cy + 76;
        let bh_bar = 7_u32;
        disp.draw_pill(bx, by, bw_bar, bh_bar, false, false);
        disp.fill_sparse_dots(bx + 2, by + 2, bw_bar - 4, bh_bar - 4, 2);

        let r0 = ((d.low - g_min) as f32 / g_span).clamp(0.0, 1.0);
        let r1 = ((d.high - g_min) as f32 / g_span).clamp(0.0, 1.0);
        let sx = bx + 2 + (r0 * ((bw_bar - 6) as f32)).round() as i32;
        let ex = bx + 2 + (r1 * ((bw_bar - 6) as f32)).round() as i32;
        let fw = (ex - sx + 2).max(6) as u32;
        disp.fill_rect(sx, by + 1, fw, bh_bar - 2, true);

        if idx == 0 {
            let rc = ((scene.temp_c - g_min) as f32 / g_span).clamp(0.0, 1.0);
            let px_cur = bx + 3 + (rc * ((bw_bar - 7) as f32)).round() as i32;
            disp.fill_rect(px_cur - 1, by + 2, 3, bh_bar - 4, false);
            disp.draw_pixel(px_cur, by + 3, true);
        }
    }

    (disp.pixels, visible)
}

fn draw_hero_weather_icon_52(disp: &mut FrameDisplay, kind: WeatherIconKind, x: i32, y: i32) {
    let rows = hero_weather_icon_52(kind);
    for (ry, bits) in rows.iter().enumerate() {
        for rx in 0..52_i32 {
            if ((bits >> (51 - rx)) & 1) == 1 {
                disp.draw_pixel(x + rx, y + (ry as i32), true);
            }
        }
    }
}

fn draw_mini_weather_icon_24(disp: &mut FrameDisplay, kind: WeatherIconKind, x: i32, y: i32) {
    let rows = mini_weather_icon_24(kind);
    for (ry, bits) in rows.iter().enumerate() {
        for rx in 0..24_i32 {
            if ((bits >> (23 - rx)) & 1) == 1 {
                disp.draw_pixel(x + rx, y + (ry as i32), true);
            }
        }
    }
}

fn to_u8g2_align(align: TextAlign) -> HorizontalAlignment {
    match align {
        TextAlign::Left => HorizontalAlignment::Left,
        TextAlign::Center => HorizontalAlignment::Center,
        TextAlign::Right => HorizontalAlignment::Right,
    }
}

fn draw_u8g2_aligned<F: u8g2_fonts::Content>(
    font: &FontRenderer,
    content: F,
    x: i32,
    baseline_y: i32,
    alignment: HorizontalAlignment,
    on: bool,
    display: &mut FrameDisplay,
) {
    let color = if on { BinaryColor::On } else { BinaryColor::Off };
    let _ = font.render_aligned(
        content,
        Point::new(x, baseline_y),
        VerticalPosition::Baseline,
        alignment,
        FontColor::Transparent(color),
        display,
    );
}

fn measure_u8g2_width(font: &FontRenderer, text: &str) -> i32 {
    font.get_rendered_dimensions(text, Point::zero(), VerticalPosition::Baseline)
        .map(|d| d.advance.x)
        .unwrap_or(0)
}

fn glyph_7x11(ch: char) -> Option<(u8, [u8; 11])> {
    match ch {
        '0' => Some((7, [0x3e, 0x63, 0x63, 0x63, 0x63, 0x63, 0x63, 0x63, 0x63, 0x63, 0x3e])),
        '1' => Some((7, [0x0c, 0x3c, 0x0c, 0x0c, 0x0c, 0x0c, 0x0c, 0x0c, 0x0c, 0x0c, 0x3f])),
        '2' => Some((7, [0x3e, 0x63, 0x03, 0x03, 0x06, 0x1c, 0x30, 0x60, 0x60, 0x63, 0x7f])),
        '3' => Some((7, [0x3e, 0x63, 0x03, 0x03, 0x1e, 0x03, 0x03, 0x03, 0x63, 0x63, 0x3e])),
        '4' => Some((7, [0x06, 0x0e, 0x1e, 0x36, 0x66, 0x66, 0x7f, 0x06, 0x06, 0x06, 0x06])),
        '5' => Some((7, [0x7f, 0x60, 0x60, 0x60, 0x7e, 0x03, 0x03, 0x03, 0x63, 0x63, 0x3e])),
        '6' => Some((7, [0x3e, 0x63, 0x60, 0x60, 0x7e, 0x63, 0x63, 0x63, 0x63, 0x63, 0x3e])),
        '7' => Some((7, [0x7f, 0x63, 0x03, 0x06, 0x06, 0x0c, 0x0c, 0x18, 0x18, 0x18, 0x18])),
        '8' => Some((7, [0x3e, 0x63, 0x63, 0x63, 0x3e, 0x63, 0x63, 0x63, 0x63, 0x63, 0x3e])),
        '9' => Some((7, [0x3e, 0x63, 0x63, 0x63, 0x63, 0x3f, 0x03, 0x03, 0x63, 0x63, 0x3e])),
        '-' => Some((7, [0x00, 0x00, 0x00, 0x00, 0x3e, 0x3e, 0x00, 0x00, 0x00, 0x00, 0x00])),
        '~' => Some((7, [0x00, 0x00, 0x00, 0x00, 0x31, 0x7b, 0x4e, 0x00, 0x00, 0x00, 0x00])),
        '°' => Some((5, [0x0e, 0x11, 0x11, 0x11, 0x0e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])),
        '%' => Some((7, [0x61, 0x63, 0x06, 0x0c, 0x18, 0x30, 0x63, 0x43, 0x00, 0x00, 0x00])),
        'C' => Some((7, [0x3e, 0x63, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x63, 0x3e])),
        ':' => Some((3, [0x00, 0x00, 0x03, 0x03, 0x00, 0x00, 0x00, 0x03, 0x03, 0x00, 0x00])),
        _ => None,
    }
}

fn measure_str_7x11(text: &str, gap: i32) -> i32 {
    let mut w = 0_i32;
    let chars: Vec<char> = text.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        w += if *ch == ' ' {
            4
        } else if let Some((gw, _)) = glyph_7x11(*ch) {
            gw as i32
        } else {
            6
        };
        if i + 1 < chars.len() {
            w += gap;
        }
    }
    w
}

fn draw_str_7x11(
    disp: &mut FrameDisplay,
    text: &str,
    x: i32,
    y: i32,
    on: bool,
    gap: i32,
    align: TextAlign,
) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let tw = measure_str_7x11(text, gap);
    let mut cx = match align {
        TextAlign::Left => x,
        TextAlign::Center => x - tw / 2,
        TextAlign::Right => x - tw,
    };
    for ch in text.chars() {
        if ch == ' ' {
            cx += 4 + gap;
            continue;
        }
        if let Some((gw, rows)) = glyph_7x11(ch) {
            for (ry, bits) in rows.iter().enumerate() {
                for rx in 0..(gw as i32) {
                    if ((bits >> ((gw as i32) - 1 - rx)) & 1) == 1 {
                        disp.draw_pixel(cx + rx, y + (ry as i32), on);
                    }
                }
            }
            cx += (gw as i32) + gap;
        } else {
            draw_micro_5x7(disp, &ch.to_string(), cx, y + 2, on, 1, TextAlign::Left);
            cx += 6 + gap;
        }
    }
    tw
}

fn digit_segments(ch: char) -> Option<[bool; 7]> {
    match ch {
        '0' => Some([true, true, true, true, true, true, false]),
        '1' => Some([false, true, true, false, false, false, false]),
        '2' => Some([true, true, false, true, true, false, true]),
        '3' => Some([true, true, true, true, false, false, true]),
        '4' => Some([false, true, true, false, false, true, true]),
        '5' => Some([true, false, true, true, false, true, true]),
        '6' => Some([true, false, true, true, true, true, true]),
        '7' => Some([true, true, true, false, false, false, false]),
        '8' => Some([true, true, true, true, true, true, true]),
        '9' => Some([true, true, true, true, false, true, true]),
        _ => None,
    }
}

fn measure_hero_temp_width(text: &str, dw: u32, gap: i32) -> i32 {
    let mut w = 0_i32;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            w += (dw as i32) + gap;
        } else if ch == '-' {
            let mw = dw.saturating_sub(6).max(8);
            w += (mw as i32) + gap;
        }
    }
    (w - gap).max(0)
}

#[allow(clippy::too_many_arguments)]
fn draw_hero_digit(
    disp: &mut FrameDisplay,
    ch: char,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    t: u32,
    shadow: bool,
    on: bool,
) {
    let Some([a, b, c, d, e, f, g]) = digit_segments(ch) else {
        return;
    };
    let (w_i32, h_i32, t_i32) = (w as i32, h as i32, t as i32);
    let mid_y = y + (h_i32 - t_i32) / 2;
    let half_h = ((h_i32 - t_i32) / 2) as u32;

    if ch == '1' {
        let bx = x + (w_i32 - t_i32) / 2 + 1;
        let bw = t.saturating_sub(1).max(2);
        let fw = (t + 2 * bw).min(w);
        let fx = (bx - bw as i32).max(x);
        let rects = [
            (bx - bw as i32, y + 1, bw, t),
            (bx, y, t, h),
            (fx, y + h_i32 - t_i32, fw, t),
        ];
        if shadow && on {
            for (rx, ry, rw, rh) in rects {
                disp.fill_halftone(rx + 2, ry + 2, rw, rh, 2);
            }
        }
        for (rx, ry, rw, rh) in rects {
            disp.fill_rect(rx, ry, rw, rh, on);
        }
        return;
    }

    let mut rects = Vec::with_capacity(7);
    if a {
        rects.push((x, y, w, t));
    }
    if d {
        rects.push((x, y + h_i32 - t_i32, w, t));
    }
    if g {
        rects.push((x, mid_y, w, t));
    }
    if f {
        rects.push((x, y, t, half_h + t));
    }
    if b {
        rects.push((x + w_i32 - t_i32, y, t, half_h + t));
    }
    let lh = (h_i32 - (mid_y - y)) as u32;
    if e {
        rects.push((x, mid_y, t, lh));
    }
    if c {
        rects.push((x + w_i32 - t_i32, mid_y, t, lh));
    }

    if shadow && on {
        for &(rx, ry, rw, rh) in &rects {
            disp.fill_halftone(rx + 2, ry + 2, rw, rh, 2);
        }
    }
    for (rx, ry, rw, rh) in rects {
        disp.fill_rect(rx, ry, rw, rh, on);
    }

    if w >= 16 {
        if a && f {
            disp.draw_pixel(x, y, !on);
            disp.draw_pixel(x + 1, y, !on);
            disp.draw_pixel(x, y + 1, !on);
        }
        if a && b {
            disp.draw_pixel(x + w_i32 - 1, y, !on);
            disp.draw_pixel(x + w_i32 - 2, y, !on);
            disp.draw_pixel(x + w_i32 - 1, y + 1, !on);
        }
        if d && e {
            disp.draw_pixel(x, y + h_i32 - 1, !on);
            disp.draw_pixel(x + 1, y + h_i32 - 1, !on);
            disp.draw_pixel(x, y + h_i32 - 2, !on);
        }
        if d && c {
            disp.draw_pixel(x + w_i32 - 1, y + h_i32 - 1, !on);
            disp.draw_pixel(x + w_i32 - 2, y + h_i32 - 1, !on);
            disp.draw_pixel(x + w_i32 - 1, y + h_i32 - 2, !on);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_hero_temp_str(
    disp: &mut FrameDisplay,
    text: &str,
    x: i32,
    y: i32,
    dw: u32,
    dh: u32,
    dt: u32,
    gap: i32,
    shadow: bool,
) -> i32 {
    let mut cx = x;
    let dh_i32 = dh as i32;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            draw_hero_digit(disp, ch, cx, y, dw, dh, dt, shadow, true);
            cx += (dw as i32) + gap;
        } else if ch == '-' {
            let mw = dw.saturating_sub(6).max(8);
            let my = y + (dh_i32 - dt as i32) / 2;
            if shadow {
                disp.fill_halftone(cx + 2, my + 2, mw, dt, 2);
            }
            disp.fill_rect(cx, my, mw, dt, true);
            cx += (mw as i32) + gap;
        }
    }
    (cx - x - gap).max(0)
}

fn micro_pixel_glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        '0' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b10010, 0b10010, 0b10010, 0b11111, 0b00010, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'C' => [0b01111, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b01111],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100],
        '~' => [0b00000, 0b00000, 0b01101, 0b10010, 0b00000, 0b00000, 0b00000],
        _ => [0; 7],
    }
}

fn draw_micro_5x7(
    disp: &mut FrameDisplay,
    text: &str,
    x: i32,
    y: i32,
    on: bool,
    gap: i32,
    align: TextAlign,
) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let chars: Vec<char> = text.chars().collect();
    let total_w = (chars.len() as i32) * 5 + ((chars.len() as i32) - 1) * gap;
    let mut cx = match align {
        TextAlign::Left => x,
        TextAlign::Center => x - total_w / 2,
        TextAlign::Right => x - total_w,
    };
    for ch in chars {
        if ch == ' ' {
            cx += 3 + gap;
            continue;
        }
        let rows = micro_pixel_glyph(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5_i32 {
                if ((bits >> (4 - rx)) & 1) == 1 {
                    disp.draw_pixel(cx + rx, y + (ry as i32), on);
                }
            }
        }
        cx += 5 + gap;
    }
    total_w
}

impl OriginDimensions for FrameDisplay {
    fn size(&self) -> Size {
        Size::new(DISPLAY_WIDTH, DISPLAY_HEIGHT)
    }
}

impl DrawTarget for FrameDisplay {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(point, color) in pixels {
            self.draw_pixel(point.x, point.y, color == BinaryColor::On);
        }
        Ok(())
    }
}

struct FrameDisplay {
    pixels: Vec<u8>,
}

impl FrameDisplay {
    fn new() -> Self {
        Self {
            pixels: vec![255; (DISPLAY_WIDTH * DISPLAY_HEIGHT) as usize],
        }
    }

    #[inline]
    fn draw_pixel(&mut self, x: i32, y: i32, on: bool) {
        if x >= 0 && y >= 0 && (x as u32) < DISPLAY_WIDTH && (y as u32) < DISPLAY_HEIGHT {
            let index = (y as u32 * DISPLAY_WIDTH + x as u32) as usize;
            self.pixels[index] = if on { 0 } else { 255 };
        }
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: u32, h: u32, on: bool) {
        for py in y..y.saturating_add(h as i32) {
            for px in x..x.saturating_add(w as i32) {
                self.draw_pixel(px, py, on);
            }
        }
    }

    fn stroke_rect(&mut self, x: i32, y: i32, w: u32, h: u32, thickness: u32, on: bool) {
        let t = thickness.min(w).min(h);
        let (t_i32, w_i32, h_i32) = (t as i32, w as i32, h as i32);
        self.fill_rect(x, y, w, t, on);
        self.fill_rect(x, y + h_i32 - t_i32, w, t, on);
        self.fill_rect(x, y, t, h, on);
        self.fill_rect(x + w_i32 - t_i32, y, t, h, on);
    }

    fn draw_chamfer_card(&mut self, x: i32, y: i32, w: u32, h: u32, border: u32, shadow: u32) {
        let (w_i32, h_i32, s_i32) = (w as i32, h as i32, shadow as i32);
        if shadow > 0 {
            self.fill_rect(x + s_i32, y + h_i32, w.saturating_sub(1), shadow, true);
            self.fill_rect(x + w_i32, y + s_i32, shadow, h.saturating_sub(1), true);
        }
        self.fill_rect(x, y, w, h, false);
        self.stroke_rect(x, y, w, h, border, true);
        for (cx, cy) in [
            (x, y),
            (x + w_i32 - 1, y),
            (x, y + h_i32 - 1),
            (x + w_i32 - 1, y + h_i32 - 1),
        ] {
            self.draw_pixel(cx, cy, false);
        }
    }

    fn draw_pill(&mut self, x: i32, y: i32, w: u32, h: u32, filled: bool, inverted: bool) {
        let (w_i32, h_i32) = (w as i32, h as i32);
        let fg = !inverted;
        let bg = inverted;
        if filled {
            self.fill_rect(x, y, w, h, fg);
        } else {
            self.fill_rect(x, y, w, h, bg);
            self.stroke_rect(x, y, w, h, 1, fg);
        }
        for (cx, cy) in [
            (x, y),
            (x + w_i32 - 1, y),
            (x, y + h_i32 - 1),
            (x + w_i32 - 1, y + h_i32 - 1),
        ] {
            self.draw_pixel(cx, cy, bg);
        }
    }

    fn fill_halftone(&mut self, x: i32, y: i32, w: u32, h: u32, step: i32) {
        let step = step.max(1);
        for py in y..y.saturating_add(h as i32) {
            for px in x..x.saturating_add(w as i32) {
                if (px + py).rem_euclid(step) == 0 {
                    self.draw_pixel(px, py, true);
                }
            }
        }
    }

    fn fill_sparse_dots(&mut self, x: i32, y: i32, w: u32, h: u32, pitch: i32) {
        let p = pitch.max(1);
        for py in y..y.saturating_add(h as i32) {
            for px in x..x.saturating_add(w as i32) {
                if px.rem_euclid(p) == 0 && py.rem_euclid(p) == 0 {
                    self.draw_pixel(px, py, true);
                }
            }
        }
    }

    fn draw_dotted_hline(&mut self, x0: i32, x1: i32, y: i32, step: i32) {
        let s = step.max(1);
        for x in x0..=x1 {
            if x.rem_euclid(s) == 0 {
                self.draw_pixel(x, y, true);
            }
        }
    }

    fn draw_dotted_vline(&mut self, x: i32, y0: i32, y1: i32, step: i32) {
        let s = step.max(1);
        for y in y0..=y1 {
            if y.rem_euclid(s) == 0 {
                self.draw_pixel(x, y, true);
            }
        }
    }

    fn draw_crosshair(&mut self, cx: i32, cy: i32, radius: i32) {
        for dx in -radius..=radius {
            self.draw_pixel(cx + dx, cy, true);
        }
        for dy in -radius..=radius {
            self.draw_pixel(cx, cy + dy, true);
        }
    }

    fn draw_line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, thickness: u32, on: bool) {
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let half = (thickness / 2) as i32;
        loop {
            if thickness <= 1 {
                self.draw_pixel(x0, y0, on);
            } else {
                self.fill_rect(x0 - half, y0 - half, thickness, thickness, on);
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }
}

fn truncate_to_width<F: Fn(&str) -> i32>(text: &str, max_w: i32, measure: F) -> String {
    if measure(text) <= max_w {
        return text.to_owned();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut cand = out.clone();
        cand.push(ch);
        if measure(&cand) > max_w {
            break;
        }
        out = cand;
    }
    out
}
