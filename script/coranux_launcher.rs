use std::collections::HashSet;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use eframe::egui::{self, Color32, Stroke, Vec2};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Application {
    name: String,
    comment: String,
    categories: Vec<String>,
    icon_name: Option<String>,
    exec: Vec<String>,
}

#[derive(Default)]
struct Launcher {
    query: String,
    category: String,
    applications: Vec<Application>,
    icon_cache: HashMap<String, egui::TextureHandle>,
    missing_icons: HashSet<String>,
    has_focus: bool,
    app_scroll: usize,
    category_scroll: f32,
    last_size: Option<Vec2>,
}

impl Launcher {
    fn new() -> Self {
        Self {
            applications: discover_applications(),
            ..Self::default()
        }
    }

    fn show(&mut self, context: &egui::Context) -> bool {
        let monitor = context
            .input(|input| input.viewport().monitor_size)
            .unwrap_or(Vec2::new(1280.0, 800.0));
        let size = Vec2::new(
            monitor.x.min(440.0).max(320.0),
            (monitor.y - 48.0).max(240.0),
        );
        if self.last_size != Some(size) {
            context.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            self.last_size = Some(size);
        }

        let (close_requested, focused) =
            context.input(|input| (input.viewport().close_requested(), input.viewport().focused));
        if focused == Some(true) {
            self.has_focus = true;
        }
        let mut close = close_requested || (self.has_focus && focused == Some(false));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(context, |ui| {
                let overlay = ui.max_rect();
                let painter = ui.painter().clone();
                let button_x = 40.0_f32.clamp(28.0, (overlay.right() - 28.0).max(28.0));
                let panel_y = overlay.bottom();
                if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
                let old_category = self.category.clone();
                let old_scroll = self.app_scroll;
                let clicked = ui.input(|input| input.pointer.primary_clicked());
                let categories = categories(&self.applications);
                if let Some(pointer) = ui.input(|input| input.pointer.hover_pos())
                    && pointer.y < panel_y
                {
                    let delta = ui.input(|input| input.raw_scroll_delta.y);
                    if pointer.x < button_x + 155.0 {
                        self.category_scroll = (self.category_scroll - delta / 54.0).max(0.0);
                    } else if !self.category.is_empty() {
                        let count = self
                            .applications
                            .iter()
                            .filter(|app| app_category(app) == self.category)
                            .count();
                        let max_scroll = count.saturating_sub(4);
                        if delta < 0.0 {
                            self.app_scroll = (self.app_scroll + 1).min(max_scroll);
                        }
                        if delta > 0.0 {
                            self.app_scroll = self.app_scroll.saturating_sub(1);
                        }
                    }
                }
                draw_category_stack(
                    ui,
                    &painter,
                    overlay,
                    button_x,
                    panel_y,
                    &categories,
                    &mut self.category,
                    &self.query,
                    &mut self.category_scroll,
                    context,
                    &mut self.icon_cache,
                    &mut self.missing_icons,
                );
                if old_category != self.category {
                    self.app_scroll = 0;
                }
                if !self.category.is_empty() {
                    let category = self.category.clone();
                    let apps = self
                        .applications
                        .iter()
                        .filter(|app| {
                            app_category(app) == category
                                && (self.query.is_empty()
                                    || app.name.to_lowercase().contains(&self.query.to_lowercase())
                                    || app
                                        .comment
                                        .to_lowercase()
                                        .contains(&self.query.to_lowercase()))
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    let mut launched = false;
                    draw_selected_category(
                        ui,
                        &painter,
                        context,
                        overlay,
                        button_x,
                        panel_y,
                        &apps,
                        &mut self.icon_cache,
                        &mut self.missing_icons,
                        &mut self.app_scroll,
                        &mut launched,
                    );
                    if launched {
                        close = true;
                    }
                }
                if clicked && old_category == self.category && old_scroll == self.app_scroll {
                    close = true;
                }
            });
        if close {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        close
    }
}

impl eframe::App for Launcher {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.show(context);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Coranux Launcher")
            .with_app_id("coranux_launcher")
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_inner_size([440.0, 720.0])
            .with_position([0.0, 0.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Coranux Launcher",
        options,
        Box::new(|_| Ok(Box::new(Launcher::new()))),
    )
}

fn category_label(category: &str) -> String {
    match category {
        "accessories" => "Accessoires".into(),
        "accessibility" => "Accès universel".into(),
        "other" => "Autres".into(),
        "office" => "Bureautique".into(),
        "development" => "Développement".into(),
        "education" => "Éducation".into(),
        "graphics" => "Graphisme".into(),
        "internet" => "Internet".into(),
        "multimedia" => "Multimédia".into(),
        "games" => "Jeux".into(),
        "science" => "Sciences".into(),
        "settings" => "Paramètres".into(),
        "system" => "Système".into(),
        _ => "Autres".into(),
    }
}

fn category_glyph(category: &str) -> &'static str {
    match category {
        "multimedia" => "♫",
        "development" => "</>",
        "education" | "science" => "✦",
        "games" => "◈",
        "graphics" => "◉",
        "internet" => "◎",
        "office" => "▤",
        "settings" | "system" => "⚙",
        "accessibility" => "◉",
        "accessories" => "◇",
        _ => "◇",
    }
}

fn draw_category_stack(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    x: f32,
    panel_y: f32,
    categories: &[String],
    selected: &mut String,
    query: &str,
    scroll: &mut f32,
    context: &egui::Context,
    icon_cache: &mut HashMap<String, egui::TextureHandle>,
    missing_icons: &mut HashSet<String>,
) {
    let visible = categories
        .iter()
        .filter(|category| {
            query.is_empty()
                || category_label(category)
                    .to_lowercase()
                    .contains(&query.to_lowercase())
        })
        .collect::<Vec<_>>();
    let top = panel_y - 22.0;
    let max_visible = ((top - 12.0) / 54.0).floor().max(1.0) as usize;
    let max_scroll = visible.len().saturating_sub(max_visible) as f32;
    *scroll = scroll.clamp(0.0, max_scroll);
    let start = *scroll as usize;
    let shown = visible
        .iter()
        .skip(start)
        .take(max_visible)
        .collect::<Vec<_>>();
    let stack_left = (x - 24.0).clamp(2.0, (rect.right() - 166.0).max(2.0));
    for (index, category) in shown.iter().enumerate() {
        let cy = top - index as f32 * 54.0;
        let capsule =
            egui::Rect::from_min_size(egui::pos2(stack_left, cy - 18.0), Vec2::new(164.0, 36.0));
        let response = ui.interact(
            capsule,
            ui.id().with(("category-pill", category.as_str())),
            egui::Sense::click(),
        );
        let active = selected == category.as_str();
        let fill = if active {
            Color32::from_rgb(120, 82, 61)
        } else if response.hovered() {
            Color32::from_rgb(43, 79, 104)
        } else {
            Color32::from_rgb(26, 43, 58)
        };
        painter.circle_filled(
            egui::pos2(x, cy),
            26.0,
            Color32::from_rgba_unmultiplied(76, 170, 203, 22),
        );
        painter.circle_filled(egui::pos2(x, cy), 22.0, fill);
        painter.circle_stroke(
            egui::pos2(x, cy),
            23.0,
            Stroke::new(
                if active { 1.8_f32 } else { 1.0_f32 },
                if active {
                    Color32::from_rgb(245, 164, 108)
                } else {
                    Color32::from_rgb(117, 180, 220)
                },
            ),
        );
        if let Some(icon) = category_icon(context, icon_cache, missing_icons, category) {
            painter.image(
                icon.id(),
                egui::Rect::from_center_size(egui::pos2(x, cy), Vec2::splat(28.0)),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            painter.text(
                egui::pos2(x, cy),
                egui::Align2::CENTER_CENTER,
                category_glyph(category),
                egui::FontId::proportional(16.0),
                Color32::from_rgb(218, 232, 245),
            );
        }
        painter.text(
            egui::pos2(x + 30.0, cy),
            egui::Align2::LEFT_CENTER,
            category_label(category),
            egui::FontId::proportional(11.0),
            Color32::from_rgb(218, 232, 245),
        );
        if response.clicked() {
            if active {
                selected.clear();
            } else {
                *selected = (*category).to_string();
            }
        }
    }
    if visible.len() > max_visible {
        painter.text(
            egui::pos2(stack_left + 82.0, rect.top() + 10.0),
            egui::Align2::CENTER_CENTER,
            format!(
                "molette · {} / {}",
                start + 1,
                visible.len() - max_visible + 1
            ),
            egui::FontId::proportional(9.0),
            Color32::from_rgb(177, 202, 216),
        );
    }
}

fn draw_selected_category(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    context: &egui::Context,
    rect: egui::Rect,
    x: f32,
    panel_y: f32,
    apps: &[Application],
    cache: &mut HashMap<String, egui::TextureHandle>,
    missing_icons: &mut HashSet<String>,
    scroll: &mut usize,
    launched: &mut bool,
) {
    let x = x.clamp(25.0, (rect.right() - 80.0).max(25.0));
    let category_anchor = egui::pos2(x, panel_y - 28.0);
    // Keep the progress badge in the gap between the category rail and the
    // applications, without moving the application orbit itself.
    let center = egui::pos2(
        (x + 155.0).clamp(155.0, rect.right() - 44.0),
        (panel_y - 120.0).clamp(70.0, panel_y - 120.0),
    );
    // Use only the upper-right arc so icons stay inside the display and clear
    // the always-visible category column. Scroll advances through the orbit.
    const VISIBLE: usize = 4;
    let max_scroll = apps.len().saturating_sub(VISIBLE);
    *scroll = (*scroll).min(max_scroll);
    let start = *scroll;
    let end = apps.len().min(start + VISIBLE);
    let visible = &apps[start..end];
    let radius_x = (rect.right() - x - 36.0).max(64.0) / 0.995;
    let radius_y = (category_anchor.y - 38.0).max(64.0) / 0.788;
    let radius = 250.0_f32.min(radius_x).min(radius_y);
    let first_angle = -56.0_f32.to_radians();
    let last_angle = -10.0_f32.to_radians();
    let positions = visible
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let t = if visible.len() <= 1 {
                0.5
            } else {
                index as f32 / (visible.len() - 1) as f32
            };
            let angle = first_angle + (last_angle - first_angle) * t;
            egui::pos2(
                (x + radius * angle.cos()).clamp(34.0, rect.right() - 30.0),
                (category_anchor.y + radius * angle.sin()).clamp(38.0, panel_y - 70.0),
            )
        })
        .collect::<Vec<_>>();
    for ((app, position), index) in visible.iter().zip(positions.iter()).zip(start..end) {
        let hit = egui::Rect::from_center_size(*position, Vec2::splat(54.0));
        let response = ui
            .interact(
                hit,
                ui.id().with(("app-orbit", index, &app.name)),
                egui::Sense::click(),
            )
            .on_hover_text(if app.comment.is_empty() {
                app.name.clone()
            } else {
                format!("{}\n{}", app.name, app.comment)
            });
        let fill = if response.hovered() {
            Color32::from_rgb(43, 79, 104)
        } else {
            Color32::from_rgba_unmultiplied(29, 58, 77, 210)
        };
        painter.circle_filled(
            *position,
            25.0,
            Color32::from_rgba_unmultiplied(76, 170, 203, 23),
        );
        painter.circle_filled(*position, 20.0, fill);
        painter.circle_stroke(
            *position,
            21.0,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(145, 208, 218, 210)),
        );
        if let Some(icon) = app
            .icon_name
            .as_deref()
            .and_then(|name| icon_texture(context, cache, missing_icons, name))
        {
            painter.image(
                icon.id(),
                egui::Rect::from_center_size(*position, Vec2::splat(27.0)),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            painter.text(
                *position,
                egui::Align2::CENTER_CENTER,
                app.name
                    .chars()
                    .next()
                    .unwrap_or('•')
                    .to_uppercase()
                    .to_string(),
                egui::FontId::proportional(17.0),
                Color32::from_rgb(245, 164, 108),
            );
        }
        if response.clicked() {
            launch(app);
            *launched = true;
        }
        painter.text(
            *position + Vec2::new(0.0, 24.0),
            egui::Align2::CENTER_TOP,
            app.name.chars().take(10).collect::<String>(),
            egui::FontId::proportional(9.0),
            Color32::from_rgb(211, 222, 230),
        );
    }
    let progress = if apps.is_empty() {
        0.0
    } else {
        end as f32 / apps.len() as f32
    };
    draw_app_progress_bubble(painter, center, start, end, apps.len(), progress);
}

fn draw_app_progress_bubble(
    painter: &egui::Painter,
    center: egui::Pos2,
    start: usize,
    end: usize,
    total: usize,
    progress: f32,
) {
    let ring_radius = 23.0;
    painter.circle_stroke(
        center,
        ring_radius,
        Stroke::new(3.0_f32, Color32::from_rgba_unmultiplied(117, 180, 220, 65)),
    );
    let segments = ((progress.clamp(0.0, 1.0) * 64.0).ceil() as usize).max(1);
    let mut previous = None;
    for index in 0..=segments {
        let angle = -std::f32::consts::FRAC_PI_2
            + std::f32::consts::TAU * progress.clamp(0.0, 1.0) * index as f32 / segments as f32;
        let point = center + Vec2::angled(angle) * ring_radius;
        if let Some(previous) = previous {
            painter.line_segment(
                [previous, point],
                Stroke::new(3.0_f32, Color32::from_rgb(117, 220, 196)),
            );
        }
        previous = Some(point);
    }
    painter.circle_filled(
        center,
        20.0,
        Color32::from_rgba_unmultiplied(13, 23, 36, 225),
    );
    painter.circle_stroke(
        center,
        21.0,
        Stroke::new(1.0_f32, Color32::from_rgb(65, 112, 139)),
    );
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        if total == 0 {
            "0/0".to_owned()
        } else {
            format!("{}–{} / {}", start + 1, end, total)
        },
        egui::FontId::proportional(8.5),
        Color32::from_rgb(218, 232, 245),
    );
}

fn icon_texture(
    context: &egui::Context,
    cache: &mut HashMap<String, egui::TextureHandle>,
    missing: &mut HashSet<String>,
    icon_name: &str,
) -> Option<egui::TextureHandle> {
    if let Some(texture) = cache.get(icon_name) {
        return Some(texture.clone());
    }
    if missing.contains(icon_name) {
        return None;
    }
    let path = PathBuf::from(icon_name);
    let path = if path.is_file() {
        Some(path)
    } else {
        icon_themes().iter().find_map(|theme| {
            freedesktop_icons::lookup(icon_name)
                .with_size(64)
                .with_theme(theme)
                .with_cache()
                .find()
        })
    };
    let Some(path) = path else {
        missing.insert(icon_name.to_owned());
        return None;
    };
    let is_svg = path.extension().is_some_and(|extension| extension == "svg");
    let Ok(bytes) = std::fs::read(path) else {
        missing.insert(icon_name.to_owned());
        return None;
    };
    let color_image = if is_svg {
        egui_extras::image::load_svg_bytes(&bytes, &Default::default()).ok()
    } else {
        egui_extras::image::load_image_bytes(&bytes).ok()
    }?;
    let texture = context.load_texture(icon_name, color_image, egui::TextureOptions::LINEAR);
    cache.insert(icon_name.to_owned(), texture.clone());
    Some(texture)
}

fn icon_themes() -> &'static [String] {
    static THEMES: OnceLock<Vec<String>> = OnceLock::new();
    THEMES.get_or_init(|| {
        let mut themes = Vec::new();
        if let Some(theme) = freedesktop_icons::default_theme_gtk() {
            themes.push(theme);
        }
        themes.extend(freedesktop_icons::list_themes());
        themes.push("hicolor".to_owned());
        let mut seen = HashSet::new();
        themes.retain(|theme| seen.insert(theme.clone()));
        themes
    })
}

fn categories(applications: &[Application]) -> Vec<String> {
    const ORDER: &[&str] = &[
        "accessories",
        "accessibility",
        "other",
        "office",
        "development",
        "education",
        "graphics",
        "internet",
        "multimedia",
        "games",
        "science",
        "settings",
        "system",
    ];
    let used = applications
        .iter()
        .map(app_category)
        .collect::<std::collections::HashSet<_>>();
    ORDER
        .iter()
        .filter(|category| used.contains(**category))
        .map(|category| (*category).to_owned())
        .collect()
}

fn app_category(app: &Application) -> String {
    let has = |values: &[&str]| {
        app.categories
            .iter()
            .any(|tag| values.contains(&tag.as_str()))
    };
    if has(&["Accessibility"]) {
        "accessibility"
    } else if has(&["Office"]) {
        "office"
    } else if has(&["Development"]) {
        "development"
    } else if has(&["Education"]) {
        "education"
    } else if has(&["Graphics", "Photography", "Scanning"]) {
        "graphics"
    } else if has(&[
        "Network",
        "WebBrowser",
        "Email",
        "InstantMessaging",
        "IRCClient",
        "Feed",
    ]) {
        "internet"
    } else if has(&[
        "AudioVideo",
        "Audio",
        "Video",
        "Player",
        "Recorder",
        "Midi",
        "Mixer",
    ]) {
        "multimedia"
    } else if has(&["Game"]) {
        "games"
    } else if has(&[
        "Science",
        "Math",
        "Astronomy",
        "Biology",
        "Chemistry",
        "Physics",
    ]) {
        "science"
    } else if has(&[
        "Settings",
        "DesktopSettings",
        "HardwareSettings",
        "X-GNOME-Settings-Panel",
    ]) {
        "settings"
    } else if has(&["System", "Monitor", "Security", "PackageManager"]) {
        "system"
    } else if has(&["Utility", "TextEditor", "FileManager", "TerminalEmulator"]) {
        "accessories"
    } else {
        "other"
    }
    .to_owned()
}

fn category_icon(
    context: &egui::Context,
    cache: &mut HashMap<String, egui::TextureHandle>,
    missing: &mut HashSet<String>,
    category: &str,
) -> Option<egui::TextureHandle> {
    let names: &[&str] = match category {
        "accessories" => &[
            "applications-utilities",
            "applications-accessories",
            "lxde-utility",
        ],
        "accessibility" => &[
            "preferences-desktop-accessibility",
            "applications-accessibility",
            "lxde-utility-accessibility",
        ],
        "other" => &["applications-other", "applications-utilities", "lxde-other"],
        "office" => &["applications-office", "libreoffice-main", "lxde-office"],
        "development" => &[
            "applications-development",
            "preferences-other",
            "lxde-development",
        ],
        "education" => &[
            "applications-education",
            "applications-science",
            "lxde-education",
        ],
        "graphics" => &[
            "applications-graphics",
            "applications-graphics-image",
            "lxde-graphics",
        ],
        "internet" => &[
            "applications-internet",
            "internet-web-browser",
            "lxde-network",
        ],
        "multimedia" => &[
            "applications-multimedia",
            "applications-audio",
            "lxde-audio-video",
        ],
        "games" => &["applications-games", "applications-game", "lxde-game"],
        "science" => &[
            "applications-science",
            "applications-education-science",
            "lxde-science",
        ],
        "settings" => &["preferences-system", "preferences-desktop", "lxde-settings"],
        "system" => &["applications-system", "computer", "lxde-system"],
        _ => return None,
    };
    names
        .iter()
        .find_map(|name| icon_texture(context, cache, missing, name))
}

fn discover_applications() -> Vec<Application> {
    let mut applications = BTreeMap::new();
    for directory in applications_directories() {
        collect_desktop_files(&directory, &mut applications);
    }
    applications.into_values().collect()
}

fn applications_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        directories.push(data_home.join("applications"));
    } else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        directories.push(home.join(".local/share/applications"));
    }
    let data_dirs =
        std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    directories.extend(std::env::split_paths(&data_dirs).map(|dir| dir.join("applications")));
    directories
}

fn collect_desktop_files(directory: &Path, applications: &mut BTreeMap<String, Application>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut paths = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "desktop"))
        .collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        let Ok(contents) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some(application) = parse_desktop_entry(&contents) else {
            continue;
        };
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        applications.entry(name.to_owned()).or_insert(application);
    }
}

fn parse_desktop_entry(contents: &str) -> Option<Application> {
    let mut in_entry = false;
    let mut values = BTreeMap::<String, String>::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        // Prefer unlocalized fields; localized variants are ignored.
        if !key.contains('[') {
            values.insert(key.to_owned(), value.to_owned());
        }
    }
    if values.get("Type")?.as_str() != "Application"
        || values.get("Hidden").is_some_and(|v| v == "true")
        || values.get("NoDisplay").is_some_and(|v| v == "true")
        || values.get("DBusActivatable").is_some_and(|v| v == "true")
    {
        return None;
    }
    let name = values.get("Name")?.trim().to_owned();
    let exec = values.get("Exec")?;
    let exec = tokenize_exec(exec)?;
    if name.is_empty() || exec.is_empty() {
        return None;
    }
    Some(Application {
        name,
        comment: values.get("Comment").cloned().unwrap_or_default(),
        categories: values
            .get("Categories")
            .map(|value| {
                value
                    .split(';')
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        icon_name: values.get("Icon").cloned(),
        exec,
    })
}

fn tokenize_exec(exec: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for ch in exec.chars() {
        if escaped {
            token.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            quoted = !quoted;
        } else if ch.is_whitespace() && !quoted {
            if !token.is_empty() {
                tokens.push(std::mem::take(&mut token));
            }
        } else {
            token.push(ch);
        }
    }
    if escaped || quoted {
        return None;
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    tokens.retain(|token| !token.starts_with('%'));
    for token in &mut tokens {
        for code in ["%f", "%F", "%u", "%U", "%i", "%c", "%k"] {
            *token = token.replace(code, "");
        }
    }
    Some(tokens)
}

fn launch(app: &Application) {
    let Some((program, arguments)) = app.exec.split_first() else {
        return;
    };
    if let Err(error) = Command::new(program).args(arguments).spawn() {
        eprintln!(
            "coranux_launcher: impossible de lancer {} : {error}",
            app.name
        );
    }
}

#[cfg(test)]
mod tests {
    use super::parse_desktop_entry;

    #[test]
    fn parses_application_and_removes_field_codes() {
        let app = parse_desktop_entry(
            "[Desktop Entry]\nType=Application\nName=Éditeur\nComment=Texte\nExec=editor --open %U\nCategories=Utility;TextEditor;\n",
        )
        .unwrap();
        assert_eq!(app.name, "Éditeur");
        assert_eq!(app.exec, ["editor", "--open"]);
        assert_eq!(app.categories, ["Utility", "TextEditor"]);
    }

    #[test]
    fn skips_hidden_entries() {
        assert!(
            parse_desktop_entry(
                "[Desktop Entry]\nType=Application\nName=Hidden\nExec=hidden\nNoDisplay=true\n"
            )
            .is_none()
        );
    }
}
