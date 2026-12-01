use eframe::egui;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex};

#[cfg(unix)]
use x11_dl::xlib;

#[repr(C)]
struct LightDMGreeter {
    _private: [u8; 0],
}

#[repr(C)]
struct LightDMSession {
    _private: [u8; 0],
}

#[repr(C)]
struct LightDMUserList {
    _private: [u8; 0],
}

#[repr(C)]
struct LightDMUser {
    _private: [u8; 0],
}

#[repr(C)]
struct GList {
    data: *mut c_void,
    next: *mut GList,
    prev: *mut GList,
}

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *mut c_char,
}

#[link(name = "lightdm-gobject-1")]
unsafe extern "C" {
    fn lightdm_greeter_new() -> *mut LightDMGreeter;
    fn lightdm_greeter_connect_to_daemon_sync(
        greeter: *mut LightDMGreeter,
        error: *mut *mut GError,
    ) -> i32;
    fn lightdm_greeter_authenticate(
        greeter: *mut LightDMGreeter,
        username: *const c_char,
        error: *mut *mut GError,
    ) -> i32;
    fn lightdm_greeter_respond(
        greeter: *mut LightDMGreeter,
        response: *const c_char,
        error: *mut *mut GError,
    ) -> i32;
    fn lightdm_greeter_cancel_authentication(
        greeter: *mut LightDMGreeter,
        error: *mut *mut GError,
    ) -> i32;
    fn lightdm_greeter_start_session_sync(
        greeter: *mut LightDMGreeter,
        session: *const c_char,
        error: *mut *mut GError,
    ) -> i32;
    fn lightdm_greeter_get_is_authenticated(greeter: *mut LightDMGreeter) -> i32;
    fn lightdm_get_sessions() -> *mut GList;
    fn lightdm_session_get_key(session: *mut LightDMSession) -> *const c_char;
    fn lightdm_session_get_name(session: *mut LightDMSession) -> *const c_char;
    fn lightdm_user_list_get_instance() -> *mut LightDMUserList;
    fn lightdm_user_list_get_users(users: *mut LightDMUserList) -> *mut GList;
    fn lightdm_user_get_name(user: *mut LightDMUser) -> *const c_char;
    fn lightdm_user_get_display_name(user: *mut LightDMUser) -> *const c_char;
    fn lightdm_user_get_uid(user: *mut LightDMUser) -> u32;
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_signal_connect_data(
        instance: *mut c_void,
        detailed_signal: *const c_char,
        c_handler: Option<unsafe extern "C" fn()>,
        data: *mut c_void,
        destroy_data: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
        connect_flags: u32,
    ) -> u64;
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_main_context_iteration(context: *mut c_void, may_block: i32) -> i32;
    fn g_error_free(error: *mut GError);
}

#[derive(Default)]
struct AuthEvents {
    prompt: Option<(String, bool)>,
    message: Option<(String, bool)>,
    complete: bool,
    reset: bool,
    info: Option<String>,
}

struct CallbackData {
    events: Arc<Mutex<AuthEvents>>,
    repaint: egui::Context,
}

#[derive(Clone)]
struct SessionOption {
    key: String,
    name: String,
    icon_path: Option<PathBuf>,
}

#[derive(Clone)]
struct UserOption {
    name: String,
    display_name: String,
}

struct GreeterApp {
    greeter: *mut LightDMGreeter,
    events: Arc<Mutex<AuthEvents>>,
    username: String,
    users: Vec<UserOption>,
    password: String,
    prompt_pending: bool,
    authentication_started: bool,
    auto_start_authentication: bool,
    status: String,
    is_error: bool,
    busy: bool,
    sessions: Vec<SessionOption>,
    selected_session: usize,
    session_picker_open: bool,
    session_icons: Vec<Option<egui::TextureHandle>>,
    brand_icon: egui::TextureHandle,
    password_is_secret: bool,
    show_password_error: bool,
    force_initial_cursor_until: std::time::Instant,
    clock: String,
    last_clock_update: std::time::Instant,
}

fn c_string(value: &str) -> Option<CString> {
    CString::new(value).ok()
}

unsafe fn string_from_ptr(value: *const c_char) -> String {
    if value.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned()
    }
}

fn lightdm_error(error: *mut GError) -> String {
    if error.is_null() {
        return "Erreur de communication avec LightDM".into();
    }
    let message = unsafe { string_from_ptr((*error).message) };
    unsafe { g_error_free(error) };
    message
}

fn sessions() -> Vec<SessionOption> {
    let mut result = Vec::new();
    unsafe {
        let mut node = lightdm_get_sessions();
        while !node.is_null() {
            let session = (*node).data.cast::<LightDMSession>();
            let key = string_from_ptr(lightdm_session_get_key(session));
            let name = string_from_ptr(lightdm_session_get_name(session));
            if !key.is_empty() {
                result.push(SessionOption {
                    key,
                    name: if name.is_empty() {
                        "Session".into()
                    } else {
                        name
                    },
                    icon_path: None,
                });
            }
            node = (*node).next;
        }
    }
    result.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    let icon_index = installed_icon_index();
    for session in &mut result {
        session.icon_path = resolve_session_icon(session, &icon_index);
    }
    result
}

fn index_icons(root: &Path, depth: usize, index: &mut HashMap<String, Vec<PathBuf>>) {
    if depth > 7 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            index_icons(&path, depth + 1, index);
        } else if path.is_file()
            && matches!(
                path.extension()
                    .and_then(|extension| extension.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("png" | "svg")
            )
        {
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                index.entry(stem.to_lowercase()).or_default().push(path);
            }
        }
    }
}

fn installed_icon_index() -> HashMap<String, Vec<PathBuf>> {
    let mut index = HashMap::new();
    for root in [
        PathBuf::from("/usr/share/icons"),
        PathBuf::from("/usr/local/share/icons"),
        PathBuf::from("/usr/share/pixmaps"),
    ] {
        index_icons(&root, 0, &mut index);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        for root in [home.join(".icons"), home.join(".local/share/icons")] {
            index_icons(&root, 0, &mut index);
        }
    }
    let current_theme = std::env::var("GTK_ICON_THEME").ok().or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let settings = home
            .map(|home| home.join(".config/gtk-3.0/settings.ini"))
            .into_iter()
            .chain([
                PathBuf::from("/etc/gtk-3.0/settings.ini"),
                PathBuf::from("/usr/share/gtk-3.0/settings.ini"),
            ]);
        settings
            .filter_map(|path| std::fs::read_to_string(path).ok())
            .flat_map(|contents| {
                contents
                    .lines()
                    .filter_map(|line| line.trim().strip_prefix("gtk-icon-theme-name="))
                    .map(|value| value.trim().trim_matches(['\'', '"']).to_owned())
                    .collect::<Vec<_>>()
            })
            .next()
    });
    for paths in index.values_mut() {
        paths.sort_by_key(|path| {
            let text = path.to_string_lossy();
            let theme = current_theme
                .as_ref()
                .is_some_and(|theme| text.contains(&format!("/{theme}/")));
            let size = if text.contains("/48x48/") || text.contains("/scalable/") {
                0
            } else if text.contains("/64x64/") || text.contains("/128x128/") {
                1
            } else if text.contains("/32x32/") {
                2
            } else {
                3
            };
            (!theme, size)
        });
    }
    index
}

fn session_icon_names(session: &SessionOption) -> Vec<String> {
    let mut names = Vec::new();
    for directory in ["/usr/share/wayland-sessions", "/usr/share/xsessions"] {
        for file in [
            Path::new(directory).join(format!("{}.desktop", session.key)),
            Path::new(directory).join(&session.key),
        ] {
            let Ok(contents) = std::fs::read_to_string(file) else {
                continue;
            };
            for line in contents.lines() {
                if let Some(icon) = line.strip_prefix("Icon=") {
                    let icon = icon.trim();
                    if !icon.is_empty() {
                        names.push(icon.to_owned());
                    }
                }
            }
        }
    }
    names.push(session.key.to_lowercase());
    names.push(
        session
            .name
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() {
                    character.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_owned(),
    );
    names.push("preferences-desktop-display".into());
    names.push("user-desktop".into());
    names.push("computer".into());
    names
}

fn resolve_session_icon(
    session: &SessionOption,
    index: &HashMap<String, Vec<PathBuf>>,
) -> Option<PathBuf> {
    session_icon_names(session).into_iter().find_map(|name| {
        let path = PathBuf::from(&name);
        if path.is_file() {
            return Some(path);
        }
        let lookup = name
            .strip_suffix(".png")
            .or_else(|| name.strip_suffix(".svg"))
            .unwrap_or(&name)
            .to_lowercase();
        index.get(&lookup).and_then(|paths| paths.first()).cloned()
    })
}

fn load_session_icon(path: &Path) -> Option<egui::ColorImage> {
    let bytes = std::fs::read(path).ok()?;
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let rgba = if extension == "svg" {
        let options = resvg::usvg::Options::default();
        let tree = resvg::usvg::Tree::from_data(&bytes, &options).ok()?;
        let size = tree.size();
        let scale = (96.0 / size.width()).min(96.0 / size.height());
        let width = (size.width() * scale).ceil() as u32;
        let height = (size.height() * scale).ceil() as u32;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        let mut pixels = pixmap.data().to_vec();
        for pixel in pixels.chunks_exact_mut(4) {
            let alpha = u16::from(pixel[3]);
            if alpha > 0 && alpha < 255 {
                for channel in &mut pixel[..3] {
                    *channel = (u16::from(*channel) * 255 / alpha).min(255) as u8;
                }
            }
        }
        image::RgbaImage::from_raw(width, height, pixels)?
    } else {
        image::load_from_memory(&bytes).ok()?.to_rgba8()
    };
    let image = image::imageops::thumbnail(&rgba, 96, 96);
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

fn load_brand_icon() -> Option<egui::ColorImage> {
    let image = image::load_from_memory(include_bytes!("../img/coranuxDE.png"))
        .ok()?
        .to_rgba8();
    let image = image::imageops::thumbnail(&image, 128, 128);
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

fn users() -> Vec<UserOption> {
    let mut result = Vec::new();
    unsafe {
        let list = lightdm_user_list_get_instance();
        if !list.is_null() {
            let mut node = lightdm_user_list_get_users(list);
            while !node.is_null() {
                let user = (*node).data.cast::<LightDMUser>();
                if !user.is_null() {
                    let uid = lightdm_user_get_uid(user);
                    let name = string_from_ptr(lightdm_user_get_name(user));
                    let display_name = string_from_ptr(lightdm_user_get_display_name(user));
                    if uid >= 1000 && uid != 65534 && !name.is_empty() {
                        result.push(UserOption { name, display_name });
                    }
                }
                node = (*node).next;
            }
        }
    }
    if result.is_empty() {
        if let Ok(passwd) = std::fs::read_to_string("/etc/passwd") {
            for line in passwd.lines() {
                let fields: Vec<_> = line.split(':').collect();
                if fields.len() < 7 {
                    continue;
                }
                let (Ok(uid), Some(name), Some(gecos), Some(shell)) = (
                    fields[2].parse::<u32>(),
                    fields.first(),
                    fields.get(4),
                    fields.get(6),
                ) else {
                    continue;
                };
                if uid < 1000
                    || uid == 65534
                    || name.is_empty()
                    || shell.ends_with("/nologin")
                    || shell.ends_with("/false")
                {
                    continue;
                }
                let display_name = gecos.split(',').next().unwrap_or_default().trim();
                result.push(UserOption {
                    name: (*name).to_owned(),
                    display_name: if display_name.is_empty() {
                        (*name).to_owned()
                    } else {
                        display_name.to_owned()
                    },
                });
            }
        }
    }
    result.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });
    result
}

unsafe extern "C" fn show_prompt(
    _greeter: *mut LightDMGreeter,
    text: *const c_char,
    kind: c_int,
    data: *mut c_void,
) {
    let callback = unsafe { &*(data.cast::<CallbackData>()) };
    callback.events.lock().unwrap().prompt = Some((unsafe { string_from_ptr(text) }, kind == 1));
    callback.repaint.request_repaint();
}

unsafe extern "C" fn show_message(
    _greeter: *mut LightDMGreeter,
    text: *const c_char,
    kind: c_int,
    data: *mut c_void,
) {
    let callback = unsafe { &*(data.cast::<CallbackData>()) };
    let text = unsafe { string_from_ptr(text) };
    let mut events = callback.events.lock().unwrap();
    if kind == 1 {
        events.message = Some((text, true));
    } else {
        events.info = Some(text);
    }
    callback.repaint.request_repaint();
}

unsafe extern "C" fn authentication_complete(_greeter: *mut LightDMGreeter, data: *mut c_void) {
    let callback = unsafe { &*(data.cast::<CallbackData>()) };
    callback.events.lock().unwrap().complete = true;
    callback.repaint.request_repaint();
}

unsafe extern "C" fn reset(_greeter: *mut LightDMGreeter, data: *mut c_void) {
    let callback = unsafe { &*(data.cast::<CallbackData>()) };
    callback.events.lock().unwrap().reset = true;
    callback.repaint.request_repaint();
}

fn current_time() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("{:02}:{:02}", (seconds / 3600) % 24, (seconds / 60) % 60)
}

fn user_initials(user: &UserOption) -> String {
    let source = if user.display_name.trim().is_empty() {
        user.name.as_str()
    } else {
        user.display_name.as_str()
    };
    let initials: String = source
        .split_whitespace()
        .take(2)
        .filter_map(|part| part.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    if initials.is_empty() {
        "?".into()
    } else {
        initials
    }
}

unsafe extern "C" fn free_callback_data(data: *mut c_void, _closure: *mut c_void) {
    drop(unsafe { Box::from_raw(data.cast::<CallbackData>()) });
}

unsafe fn connect_signal(
    greeter: *mut LightDMGreeter,
    name: &str,
    handler: unsafe extern "C" fn(),
    data: *mut c_void,
) {
    let signal = CString::new(name).unwrap();
    unsafe {
        g_signal_connect_data(
            greeter.cast(),
            signal.as_ptr(),
            Some(handler),
            data,
            Some(free_callback_data),
            0,
        );
    }
}

impl GreeterApp {
    fn pump_lightdm_events(&mut self) {
        unsafe { while g_main_context_iteration(ptr::null_mut(), 0) != 0 {} }
        let (prompt, message, info, complete, reset) = {
            let mut events = self.events.lock().unwrap();
            (
                events.prompt.take(),
                events.message.take(),
                events.info.take(),
                std::mem::take(&mut events.complete),
                std::mem::take(&mut events.reset),
            )
        };
        if let Some((text, secret)) = prompt {
            if !self.show_password_error {
                self.status = text;
                self.is_error = false;
            }
            self.prompt_pending = true;
            self.authentication_started = true;
            self.password_is_secret = secret;
            self.busy = false;
        }
        if let Some((text, is_error)) = message {
            if !self.show_password_error {
                self.status = text;
                self.is_error = is_error;
            }
        }
        if let Some(text) = info.filter(|text| !text.trim().is_empty()) {
            if !self.show_password_error {
                self.status = text;
                self.is_error = false;
            }
        }
        if reset {
            self.prompt_pending = false;
            self.authentication_started = false;
            self.busy = false;
            self.password.clear();
        }
        if complete {
            self.busy = false;
            self.prompt_pending = false;
            self.authentication_started = false;
            if unsafe { lightdm_greeter_get_is_authenticated(self.greeter) } != 0 {
                self.start_selected_session();
            } else {
                self.status = "Mot de passe incorrect. Réessaie.".into();
                self.is_error = true;
                self.show_password_error = true;
                self.password.clear();
                // LightDM expects another authenticate() call after a failed
                // attempt before it will issue a fresh password prompt.
                self.auto_start_authentication = true;
            }
        }
    }

    fn start_selected_session(&mut self) {
        let Some(session) = self.sessions.get(self.selected_session) else {
            self.status = "Aucune session disponible dans LightDM.".into();
            self.is_error = true;
            return;
        };
        let Some(key) = c_string(&session.key) else {
            self.status = "Identifiant de session invalide.".into();
            self.is_error = true;
            return;
        };
        self.status = format!("Démarrage de {}…", session.name);
        let mut error = ptr::null_mut();
        if unsafe { lightdm_greeter_start_session_sync(self.greeter, key.as_ptr(), &mut error) }
            == 0
        {
            self.status = lightdm_error(error);
            self.is_error = true;
        }
    }

    fn submit(&mut self) {
        if !self.prompt_pending || self.busy {
            return;
        }
        let Some(response) = c_string(&self.password) else {
            self.status = "La réponse contient un caractère invalide.".into();
            self.is_error = true;
            return;
        };
        let mut error = ptr::null_mut();
        if unsafe { lightdm_greeter_respond(self.greeter, response.as_ptr(), &mut error) } == 0 {
            self.status = lightdm_error(error);
            self.is_error = true;
            self.busy = false;
        } else {
            self.password.clear();
            self.prompt_pending = false;
            self.status = "Vérification des identifiants…".into();
            self.busy = true;
            self.pump_lightdm_events();
        }
    }

    fn start_authentication(&mut self) {
        if self.username.trim().is_empty() || self.authentication_started || self.busy {
            return;
        }
        let Some(username) = c_string(self.username.trim()) else {
            self.status = "Le nom d’utilisateur contient un caractère invalide.".into();
            self.is_error = true;
            self.auto_start_authentication = false;
            return;
        };
        let mut error = ptr::null_mut();
        if !self.show_password_error {
            self.status = "Connexion à LightDM…".into();
        }
        self.busy = true;
        if !self.show_password_error {
            self.is_error = false;
        }
        if unsafe { lightdm_greeter_authenticate(self.greeter, username.as_ptr(), &mut error) } == 0
        {
            self.status = lightdm_error(error);
            self.is_error = true;
            self.busy = false;
            self.auto_start_authentication = false;
            return;
        }
        self.authentication_started = true;
        self.auto_start_authentication = false;
        self.status = "Mot de passe incorrect. Veuillez réessayer.".into();
        self.pump_lightdm_events();
    }
}

impl eframe::App for GreeterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump_lightdm_events();
        if self.last_clock_update.elapsed() >= std::time::Duration::from_secs(1) {
            self.clock = current_time();
            self.last_clock_update = std::time::Instant::now();
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let enter_pressed = ctx.input(|input| input.key_pressed(egui::Key::Enter));
        let mut selected_user_changed = false;
        let mut submit = false;
        let mut start_manual_authentication = false;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(7, 12, 20)))
            .show(ctx, |ui| {
                let screen = ui.max_rect();
                let painter = ui.painter();
                let accent = egui::Color32::from_rgb(245, 164, 108);
                let cyan = egui::Color32::from_rgb(111, 216, 215);
                let text = egui::Color32::from_rgb(218, 232, 245);
                let muted = egui::Color32::from_rgb(117, 151, 174);

                painter.circle_filled(
                    egui::pos2(
                        screen.left() + screen.width() * 0.18,
                        screen.top() + screen.height() * 0.48,
                    ),
                    screen.height() * 0.43,
                    egui::Color32::from_rgba_unmultiplied(9, 72, 91, 24),
                );
                painter.circle_filled(
                    egui::pos2(
                        screen.right() - screen.width() * 0.12,
                        screen.top() + screen.height() * 0.25,
                    ),
                    screen.height() * 0.35,
                    egui::Color32::from_rgba_unmultiplied(32, 42, 94, 20),
                );
                for index in 0..54 {
                    let x = ((index * 97 + 31) % 997) as f32 / 997.0;
                    let y = ((index * 193 + 17) % 991) as f32 / 991.0;
                    let radius = if index % 7 == 0 { 1.5 } else { 0.8 };
                    let color = if index % 3 == 0 { cyan } else { text };
                    painter.circle_filled(
                        egui::pos2(
                            screen.left() + x * screen.width(),
                            screen.top() + y * screen.height(),
                        ),
                        radius,
                        color.gamma_multiply(0.22),
                    );
                }

                let header_bottom = screen.top() + 64.0;
                painter.line_segment(
                    [
                        egui::pos2(screen.left(), header_bottom),
                        egui::pos2(screen.right(), header_bottom),
                    ],
                    egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgba_unmultiplied(87, 125, 148, 70),
                    ),
                );
                painter.text(
                    egui::pos2(screen.left() + 66.0, screen.top() + 32.0),
                    egui::Align2::LEFT_CENTER,
                    "CORANUX DE",
                    egui::FontId::proportional(15.0),
                    egui::Color32::from_rgb(236, 223, 205),
                );
                let brand_rect = egui::Rect::from_min_size(
                    egui::pos2(screen.left() + 24.0, screen.top() + 14.0),
                    egui::vec2(36.0, 36.0),
                );
                painter.image(
                    self.brand_icon.id(),
                    brand_rect,
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
                painter.text(
                    egui::pos2(screen.right() - 32.0, screen.top() + 32.0),
                    egui::Align2::RIGHT_CENTER,
                    &self.clock,
                    egui::FontId::proportional(15.0),
                    text,
                );

                let center = egui::pos2(screen.center().x, screen.center().y);
                let login_circle_radius = (screen.height() * 0.34)
                    .min(screen.width() * 0.27)
                    .max(190.0);
                painter.circle_filled(
                    center,
                    login_circle_radius,
                    egui::Color32::from_rgba_unmultiplied(10, 20, 32, 150),
                );
                painter.circle_stroke(
                    center,
                    login_circle_radius,
                    egui::Stroke::new(
                        1.2_f32,
                        egui::Color32::from_rgba_unmultiplied(111, 216, 215, 42),
                    ),
                );
                painter.circle_stroke(
                    center,
                    login_circle_radius - 9.0,
                    egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgba_unmultiplied(181, 211, 224, 20),
                    ),
                );
                let slot_count = self.users.len().max(6);
                let orbit_radius = (screen.width() * 0.34)
                    .min(screen.height() * 0.29)
                    .max(92.0);
                let bubble_radius = if slot_count >= 14 {
                    34.0
                } else if slot_count >= 9 {
                    40.0
                } else {
                    47.0
                };

                painter.circle_stroke(
                    center,
                    orbit_radius,
                    egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgba_unmultiplied(111, 216, 215, 30),
                    ),
                );
                painter.circle_stroke(
                    center,
                    orbit_radius * 0.76,
                    egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgba_unmultiplied(145, 208, 218, 18),
                    ),
                );

                for index in 0..slot_count {
                    let angle = -std::f32::consts::FRAC_PI_2
                        + index as f32 * std::f32::consts::TAU / slot_count as f32;
                    let position = center + egui::Vec2::angled(angle) * orbit_radius;
                    let is_user = index < self.users.len();
                    let is_selected = is_user && self.users[index].name == self.username;
                    let node_color = if is_selected { accent } else { cyan };
                    let line_color = if is_selected { accent } else { cyan };
                    painter.line_segment(
                        [
                            center + egui::Vec2::angled(angle) * 96.0,
                            position - egui::Vec2::angled(angle) * bubble_radius,
                        ],
                        egui::Stroke::new(
                            if is_selected { 1.7_f32 } else { 1.0_f32 },
                            line_color.gamma_multiply(if is_user { 0.42 } else { 0.12 }),
                        ),
                    );

                    if is_user {
                        let user = &self.users[index];
                        let hit_rect = egui::Rect::from_center_size(
                            position,
                            egui::vec2(bubble_radius * 2.5, bubble_radius * 2.8),
                        );
                        let response = ui.interact(
                            hit_rect,
                            ui.id().with(("user-bubble", index)),
                            egui::Sense::click(),
                        );
                        let glow = if is_selected {
                            24
                        } else if response.hovered() {
                            18
                        } else {
                            10
                        };
                        painter.circle_filled(
                            position,
                            bubble_radius + 17.0,
                            egui::Color32::from_rgba_unmultiplied(
                                node_color.r(),
                                node_color.g(),
                                node_color.b(),
                                glow,
                            ),
                        );
                        painter.circle_filled(
                            position,
                            bubble_radius + 8.0,
                            egui::Color32::from_rgb(13, 23, 36),
                        );
                        painter.circle_filled(
                            position,
                            bubble_radius,
                            if is_selected {
                                egui::Color32::from_rgb(37, 42, 48)
                            } else {
                                egui::Color32::from_rgb(21, 38, 53)
                            },
                        );
                        painter.circle_stroke(
                            position,
                            bubble_radius,
                            egui::Stroke::new(
                                if is_selected { 2.2_f32 } else { 1.2_f32 },
                                node_color.gamma_multiply(if is_selected { 1.0 } else { 0.72 }),
                            ),
                        );
                        painter.circle_stroke(
                            position,
                            bubble_radius - 6.0,
                            egui::Stroke::new(
                                1.0_f32,
                                egui::Color32::from_rgba_unmultiplied(181, 211, 224, 45),
                            ),
                        );
                        painter.text(
                            position,
                            egui::Align2::CENTER_CENTER,
                            user_initials(user),
                            egui::FontId::proportional(bubble_radius * 0.72),
                            text,
                        );
                        let label = if user.display_name.trim().is_empty() {
                            user.name.as_str()
                        } else {
                            user.display_name.as_str()
                        };
                        painter.text(
                            position + egui::vec2(0.0, bubble_radius + 16.0),
                            egui::Align2::CENTER_TOP,
                            label,
                            egui::FontId::proportional(14.0),
                            if is_selected { text } else { muted },
                        );
                        if response.clicked()
                            && (self.username != user.name
                                || (!self.authentication_started
                                    && !self.prompt_pending
                                    && !self.busy))
                        {
                            if self.username != user.name {
                                self.username = user.name.clone();
                            }
                            selected_user_changed = true;
                        }
                        if response.hovered() {
                            response.on_hover_text(&user.name);
                        }
                    } else {
                        painter.circle_filled(
                            position,
                            bubble_radius + 8.0,
                            egui::Color32::from_rgba_unmultiplied(34, 57, 73, 65),
                        );
                        painter.circle_filled(
                            position,
                            bubble_radius,
                            egui::Color32::from_rgba_unmultiplied(18, 32, 46, 190),
                        );
                        painter.circle_stroke(
                            position,
                            bubble_radius,
                            egui::Stroke::new(
                                1.0_f32,
                                egui::Color32::from_rgba_unmultiplied(111, 166, 184, 75),
                            ),
                        );
                        painter.circle_stroke(
                            position,
                            bubble_radius - 7.0,
                            egui::Stroke::new(
                                1.0_f32,
                                egui::Color32::from_rgba_unmultiplied(111, 166, 184, 28),
                            ),
                        );
                        painter.text(
                            position,
                            egui::Align2::CENTER_CENTER,
                            "·",
                            egui::FontId::proportional(38.0),
                            egui::Color32::from_rgba_unmultiplied(156, 194, 207, 115),
                        );
                        painter.text(
                            position + egui::vec2(0.0, bubble_radius + 16.0),
                            egui::Align2::CENTER_TOP,
                            "Libre",
                            egui::FontId::proportional(12.0),
                            egui::Color32::from_rgba_unmultiplied(117, 151, 174, 125),
                        );
                    }
                }
            });

        let screen = ctx.screen_rect();
        let screen_width = screen.width();
        egui::Area::new("login-controls".into())
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let panel_width = (screen_width - 40.0)
                    .min(520.0)
                    .min(screen.height() * 0.68)
                    .max(280.0);
                let control_width = (panel_width * 0.52).clamp(180.0, 300.0);
                ui.set_width(panel_width);
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    ui.add_space(8.0);
                    let display_name = self
                        .users
                        .iter()
                        .find(|user| user.name == self.username)
                        .map(|user| {
                            if user.display_name.trim().is_empty() {
                                user.name.as_str()
                            } else {
                                user.display_name.as_str()
                            }
                        })
                        .unwrap_or("Choisis une bulle utilisateur");
                    ui.label(
                        egui::RichText::new(display_name)
                            .size(19.0)
                            .strong()
                            .color(egui::Color32::from_rgb(218, 232, 245)),
                    );
                    ui.add_space(5.0);
                    let status_color = if self.is_error {
                        egui::Color32::from_rgb(255, 157, 145)
                    } else if self.busy {
                        egui::Color32::from_rgb(111, 216, 215)
                    } else {
                        egui::Color32::from_rgb(150, 174, 193)
                    };
                    ui.label(
                        egui::RichText::new(format!("•  {}", self.status))
                            .size(12.0)
                            .color(status_color),
                    );
                    ui.add_space(12.0);
                    ui.vertical_centered(|ui| {
                        if self.users.is_empty() {
                            ui.add_sized(
                                [control_width, 42.0],
                                egui::TextEdit::singleline(&mut self.username)
                                    .hint_text("Nom d’utilisateur")
                                    .margin(egui::vec2(13.0, 10.0)),
                            );
                            ui.add_space(8.0);
                        }
                        let password = egui::TextEdit::singleline(&mut self.password)
                            .hint_text(if self.prompt_pending {
                                "Mot de passe"
                            } else {
                                "En attente de LightDM…"
                            })
                            .password(self.password_is_secret)
                            .desired_width(control_width)
                            .margin(egui::vec2(13.0, 11.0));
                        ui.add_enabled_ui(!self.busy && self.prompt_pending, |ui| {
                            ui.add_sized([control_width, 44.0], password)
                        });
                        ui.add_space(10.0);
                        let manual_login = self.users.is_empty() && !self.authentication_started;
                        let button = egui::Button::new(
                            egui::RichText::new(if self.busy {
                                "Connexion…"
                            } else if manual_login {
                                "Continuer"
                            } else {
                                "Se connecter"
                            })
                            .strong()
                            .color(egui::Color32::from_rgb(11, 24, 34)),
                        )
                        .fill(egui::Color32::from_rgb(245, 164, 108))
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgb(255, 199, 153),
                        ))
                        .corner_radius(egui::CornerRadius::same(11))
                        .min_size(egui::vec2(control_width, 46.0));
                        let button_ready = if self.users.is_empty() {
                            !self.username.trim().is_empty() && !self.authentication_started
                        } else {
                            self.prompt_pending && !self.sessions.is_empty()
                        };
                        if ui.add_enabled(!self.busy && button_ready, button).clicked() {
                            if self.users.is_empty() {
                                start_manual_authentication = true;
                            } else {
                                submit = true;
                            }
                        }
                    });
                    ui.add_space(8.0);
                });
            });

        let current_session = self
            .sessions
            .get(self.selected_session)
            .map(|session| session.name.as_str())
            .unwrap_or("Aucune session");
        egui::Area::new("session-bubble".into())
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-24.0, 78.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let label = egui::RichText::new(format!("{current_session}  ⌄"))
                    .size(13.0)
                    .strong()
                    .color(egui::Color32::from_rgb(218, 232, 245));
                let button = if let Some(icon) = self
                    .session_icons
                    .get(self.selected_session)
                    .and_then(Option::as_ref)
                {
                    egui::Button::image_and_text(
                        egui::Image::new((icon.id(), egui::vec2(22.0, 22.0))),
                        label,
                    )
                } else {
                    egui::Button::new(label)
                }
                .fill(egui::Color32::from_rgba_unmultiplied(14, 24, 37, 235))
                .stroke(egui::Stroke::new(
                    1.0_f32,
                    egui::Color32::from_rgb(65, 112, 139),
                ))
                .corner_radius(egui::CornerRadius::same(24))
                .min_size(egui::vec2(150.0, 48.0));
                if ui.add(button).clicked() {
                    self.session_picker_open = !self.session_picker_open;
                }
            });

        if self.session_picker_open {
            egui::Area::new("session-bubbles".into())
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-24.0, 134.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgba_unmultiplied(14, 24, 37, 245))
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgb(65, 112, 139),
                        ))
                        .corner_radius(egui::CornerRadius::same(18))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            let picker_width = (screen_width - 48.0).min(520.0).max(220.0);
                            ui.set_width(picker_width);
                            egui::ScrollArea::vertical()
                                .max_height(screen.height() * 0.58)
                                .show(ui, |ui| {
                                    ui.set_width(picker_width);
                                    ui.horizontal_wrapped(|ui| {
                                        for (index, session) in self.sessions.iter().enumerate() {
                                            let selected = index == self.selected_session;
                                            let color = if selected {
                                                egui::Color32::from_rgb(245, 164, 108)
                                            } else {
                                                egui::Color32::from_rgb(111, 216, 215)
                                            };
                                            let icon = self
                                                .session_icons
                                                .get(index)
                                                .and_then(Option::as_ref);
                                            let (item_rect, response) = ui.allocate_exact_size(
                                                egui::vec2(96.0, 102.0),
                                                egui::Sense::click(),
                                            );
                                            let center = egui::pos2(
                                                item_rect.center().x,
                                                item_rect.top() + 34.0,
                                            );
                                            ui.painter().circle_filled(
                                                center,
                                                31.0,
                                                egui::Color32::from_rgb(21, 38, 53),
                                            );
                                            ui.painter().circle_stroke(
                                                center,
                                                31.0,
                                                egui::Stroke::new(
                                                    if selected { 2.0_f32 } else { 1.0_f32 },
                                                    color,
                                                ),
                                            );
                                            if let Some(icon) = icon {
                                                let icon_size = icon.size_vec2();
                                                let scale =
                                                    (34.0 / icon_size.x).min(34.0 / icon_size.y);
                                                let rect = egui::Rect::from_center_size(
                                                    center,
                                                    icon_size * scale,
                                                );
                                                ui.painter().image(
                                                    icon.id(),
                                                    rect,
                                                    egui::Rect::from_min_max(
                                                        egui::Pos2::ZERO,
                                                        egui::pos2(1.0, 1.0),
                                                    ),
                                                    egui::Color32::WHITE,
                                                );
                                            } else {
                                                let initial = session
                                                    .name
                                                    .chars()
                                                    .next()
                                                    .unwrap_or('?')
                                                    .to_uppercase()
                                                    .to_string();
                                                ui.painter().text(
                                                    center,
                                                    egui::Align2::CENTER_CENTER,
                                                    initial,
                                                    egui::FontId::proportional(24.0),
                                                    egui::Color32::from_rgb(218, 232, 245),
                                                );
                                            }
                                            let mut short_name: String =
                                                session.name.chars().take(13).collect();
                                            if session.name.chars().count() > 13 {
                                                short_name.push('…');
                                            }
                                            ui.painter().text(
                                                egui::pos2(center.x, item_rect.top() + 80.0),
                                                egui::Align2::CENTER_CENTER,
                                                short_name,
                                                egui::FontId::proportional(11.0),
                                                egui::Color32::from_rgb(218, 232, 245),
                                            );
                                            if response.clicked() {
                                                self.selected_session = index;
                                                self.session_picker_open = false;
                                            }
                                            response.on_hover_text(&session.name);
                                        }
                                    });
                                });
                        });
                });
        }

        if enter_pressed && !self.session_picker_open && !self.busy {
            if self.users.is_empty() && !self.authentication_started {
                start_manual_authentication = true;
            } else if self.prompt_pending {
                submit = true;
            }
        }

        if selected_user_changed {
            if self.authentication_started {
                let mut error = ptr::null_mut();
                unsafe { lightdm_greeter_cancel_authentication(self.greeter, &mut error) };
                if !error.is_null() {
                    unsafe { g_error_free(error) };
                }
            }
            self.authentication_started = false;
            self.prompt_pending = false;
            self.busy = false;
            self.password.clear();
            self.auto_start_authentication = true;
        }
        if start_manual_authentication {
            self.auto_start_authentication = true;
        }
        if self.auto_start_authentication {
            self.start_authentication();
        }
        if submit {
            self.show_password_error = false;
            self.submit();
        }
        // Apply this after widgets have selected their cursor for the frame;
        // otherwise egui can overwrite the initial native cursor shape.
        if std::time::Instant::now() < self.force_initial_cursor_until {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
}

fn x11_screen_size() -> Option<[f32; 2]> {
    #[cfg(unix)]
    unsafe {
        let xlib = xlib::Xlib::open().ok()?;
        let display = (xlib.XOpenDisplay)(ptr::null());
        if display.is_null() {
            return None;
        }
        let screen = (xlib.XDefaultScreen)(display);
        let width = (xlib.XDisplayWidth)(display, screen);
        let height = (xlib.XDisplayHeight)(display, screen);
        (xlib.XCloseDisplay)(display);
        if width > 0 && height > 0 {
            Some([width as f32, height as f32])
        } else {
            None
        }
    }
    #[cfg(not(unix))]
    {
        None
    }
}

fn main() {
    let greeter = unsafe { lightdm_greeter_new() };
    let mut error = ptr::null_mut();
    if greeter.is_null()
        || unsafe { lightdm_greeter_connect_to_daemon_sync(greeter, &mut error) } == 0
    {
        eprintln!("coranux_greeter: {}", lightdm_error(error));
        std::process::exit(1);
    }

    let sessions = sessions();
    let users = users();
    let environment_username = std::env::var("LIGHTDM_USER").unwrap_or_default();
    let initial_username = if users.iter().any(|user| user.name == environment_username) {
        environment_username
    } else {
        users
            .first()
            .map(|user| user.name.clone())
            .unwrap_or_default()
    };
    let selected_session = std::env::var("LIGHTDM_SESSION")
        .ok()
        .and_then(|key| sessions.iter().position(|session| session.key == key))
        .or_else(|| sessions.iter().position(|session| session.key == "coranux"))
        .unwrap_or(0);
    let events = Arc::new(Mutex::new(AuthEvents::default()));
    let screen_size = x11_screen_size().unwrap_or([1920.0, 1080.0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(screen_size)
            .with_fullscreen(true)
            .with_resizable(false)
            .with_decorations(false)
            .with_window_level(egui::viewport::WindowLevel::AlwaysOnTop)
            .with_title("Coranux Greeter"),
        ..Default::default()
    };
    let app_events = events.clone();
    let result = eframe::run_native(
        "Coranux Greeter",
        options,
        Box::new(move |cc| {
            unsafe {
                connect_signal(
                    greeter,
                    "show-prompt",
                    std::mem::transmute::<
                        unsafe extern "C" fn(
                            *mut LightDMGreeter,
                            *const c_char,
                            c_int,
                            *mut c_void,
                        ),
                        unsafe extern "C" fn(),
                    >(show_prompt),
                    Box::into_raw(Box::new(CallbackData {
                        events: app_events.clone(),
                        repaint: cc.egui_ctx.clone(),
                    }))
                    .cast::<c_void>(),
                );
                connect_signal(
                    greeter,
                    "show-message",
                    std::mem::transmute::<
                        unsafe extern "C" fn(
                            *mut LightDMGreeter,
                            *const c_char,
                            c_int,
                            *mut c_void,
                        ),
                        unsafe extern "C" fn(),
                    >(show_message),
                    Box::into_raw(Box::new(CallbackData {
                        events: app_events.clone(),
                        repaint: cc.egui_ctx.clone(),
                    }))
                    .cast::<c_void>(),
                );
                connect_signal(
                    greeter,
                    "authentication-complete",
                    std::mem::transmute::<
                        unsafe extern "C" fn(*mut LightDMGreeter, *mut c_void),
                        unsafe extern "C" fn(),
                    >(authentication_complete),
                    Box::into_raw(Box::new(CallbackData {
                        events: app_events.clone(),
                        repaint: cc.egui_ctx.clone(),
                    }))
                    .cast::<c_void>(),
                );
                connect_signal(
                    greeter,
                    "reset",
                    std::mem::transmute::<
                        unsafe extern "C" fn(*mut LightDMGreeter, *mut c_void),
                        unsafe extern "C" fn(),
                    >(reset),
                    Box::into_raw(Box::new(CallbackData {
                        events: app_events.clone(),
                        repaint: cc.egui_ctx.clone(),
                    }))
                    .cast::<c_void>(),
                );
            }
            let brand_icon = cc.egui_ctx.load_texture(
                "coranux-de-brand",
                load_brand_icon().expect("embedded Coranux DE logo must be a valid PNG"),
                egui::TextureOptions::LINEAR,
            );
            let session_icons = sessions
                .iter()
                .enumerate()
                .map(|(index, session)| {
                    if session.key.eq_ignore_ascii_case("coranux") {
                        Some(brand_icon.clone())
                    } else {
                        session
                            .icon_path
                            .as_deref()
                            .and_then(load_session_icon)
                            .map(|image| {
                                cc.egui_ctx.load_texture(
                                    format!("session-icon-{index}"),
                                    image,
                                    egui::TextureOptions::LINEAR,
                                )
                            })
                    }
                })
                .collect();
            Ok(Box::new(GreeterApp {
                greeter,
                events: app_events,
                username: initial_username,
                users,
                password: String::new(),
                prompt_pending: false,
                authentication_started: false,
                auto_start_authentication: true,
                status: "Saisis ton nom d’utilisateur pour commencer.".into(),
                is_error: false,
                busy: false,
                sessions,
                selected_session,
                session_picker_open: false,
                session_icons,
                brand_icon,
                password_is_secret: true,
                show_password_error: false,
                force_initial_cursor_until: std::time::Instant::now()
                    + std::time::Duration::from_millis(700),
                clock: current_time(),
                last_clock_update: std::time::Instant::now(),
            }))
        }),
    );
    if let Err(error) = result {
        eprintln!("coranux_greeter: {error}");
        std::process::exit(1);
    }
}
