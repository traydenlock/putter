//! Interface themes. They are Plasma color schemes (`.colors` files); the
//! desktop's own scheme is read from `kdeglobals`.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use rustconn_core::config::ColorScheme;
use rustconn_core::terminal_themes::{FOLLOW_SYSTEM_THEME, TerminalTheme, parse_hex_channels};

/// The theme that takes its colors from the desktop.
pub const DESKTOP: &str = "Desktop";

#[derive(rust_embed::RustEmbed)]
#[folder = "assets/color-schemes"]
struct Files;

/// File name without its ending, and the terminal theme that goes with it.
/// The order is the one of the chooser.
const BUILT_IN: &[(&str, &str)] = &[
    ("BreezeDark", "Breeze"),
    ("BreezeLight", "Breeze Light"),
    ("BreezeClassic", "Breeze Light"),
    ("OxygenDark", "Breeze"),
    ("Oxygen", "Breeze Light"),
    ("OxygenCold", "Breeze Light"),
    ("ObsidianCoast", "Breeze"),
    ("WontonSoup", "Nord"),
    ("ZionReversed", "White on Black"),
    ("Zion", "Black on White"),
    ("BlueDeep", "Night Owl"),
    ("CherryBlossom", "Rosé Pine Dawn"),
    ("Desert", "Gruvbox Light"),
    ("EveningLilac", "Dracula"),
    ("HighlandMist", "Breeze Light"),
    ("Honeycomb", "Breeze Light"),
    ("MidnightMeadow", "Everforest Dark"),
    ("Norway", "Breeze Light"),
    ("Steel", "Breeze Light"),
    ("StoneOrchid", "Breeze Light"),
    ("Terra", "Gruvbox Light"),
    ("WhitePeach", "Breeze Light"),
    ("Whitewater", "Breeze Light"),
    ("PlasmaMidnight", "Plasma Midnight"),
    ("Nordic", "Nord"),
    ("NordicDarker", "Nord"),
    ("Sweet", "Sweet"),
    ("Layan", "Breeze"),
    ("LayanLight", "Breeze Light"),
    ("ArcDark", "Nord"),
    ("Arc", "Breeze Light"),
    ("MateriaDark", "Material Ocean"),
    ("MateriaLight", "Breeze Light"),
    ("WhiteSurDark", "One Dark"),
    ("WhiteSur", "One Light"),
    ("CatppuccinMochaMauve", "Catppuccin Mocha"),
    ("CatppuccinMacchiatoMauve", "Catppuccin Macchiato"),
    ("CatppuccinFrappeMauve", "Catppuccin Frappé"),
    ("CatppuccinLatteMauve", "Catppuccin Latte"),
    ("Dracula", "Dracula"),
    ("TokyoNight", "Tokyo Night"),
    ("OneDark", "One Dark"),
    ("GruvboxDark", "Gruvbox Dark"),
    ("GruvboxLight", "Gruvbox Light"),
    ("EverforestDark", "Everforest Dark"),
    ("RosePine", "Rosé Pine"),
    ("RosePineDawn", "Rosé Pine Dawn"),
];
/// How many entries of `BUILT_IN` come from KDE itself.
const FROM_KDE: usize = 23;

/// What a scheme says, as `0xRRGGBB`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Colors {
    pub dark: bool,
    pub window: u32,
    pub fg: u32,
    pub dim: u32,
    pub header: u32,
    pub view: u32,
    pub button: u32,
    pub accent: u32,
    pub accent_fg: u32,
    pub link: u32,
    pub ok: u32,
    pub warn: u32,
    pub error: u32,
}

#[derive(Clone, Debug)]
pub struct Scheme {
    pub id: String,
    pub name: String,
    pub terminal: &'static str,
    pub from_kde: bool,
    pub colors: Colors,
}

type Groups = HashMap<String, HashMap<String, String>>;

/// Adds the entries of an INI file; later files win.
fn read_ini(text: &str, into: &mut Groups) {
    let mut group = String::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        if let Some(g) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            group = g.to_string();
        } else if let Some((k, v)) = line.split_once('=') {
            into.entry(group.clone()).or_default().insert(k.trim().to_string(), v.trim().to_string());
        }
    }
}
fn color(v: &str) -> Option<u32> {
    if let Some(h) = v.strip_prefix('#') {
        let [r, g, b, _] = parse_hex_channels(h)?;
        return Some(u32::from_be_bytes([0, r, g, b]));
    }
    let mut parts = v.split(',').map(|n| n.trim().parse::<u8>().ok());
    let (r, g, b) = (parts.next()??, parts.next()??, parts.next()??);
    Some(u32::from_be_bytes([0, r, g, b]))
}

fn channels(c: u32) -> [f32; 3] {
    let [_, r, g, b] = c.to_be_bytes();
    [r, g, b].map(|v| f32::from(v) / 255.)
}
pub fn mix(a: u32, b: u32, part: f32) -> u32 {
    let (a, b) = (channels(a), channels(b));
    let c = |i: usize| ((a[i] + (b[i] - a[i]) * part) * 255.).round().clamp(0., 255.) as u8;
    u32::from_be_bytes([0, c(0), c(1), c(2)])
}
fn luminance(c: u32) -> f32 {
    let [r, g, b] = channels(c).map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
/// The WCAG contrast of two colors, 1 to 21.
pub fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
/// `c`, moved towards `fg` until it can be read on every one of `on`.
fn readable(c: u32, fg: u32, on: &[u32], least: f32) -> u32 {
    (0..=10)
        .map(|i| mix(c, fg, i as f32 / 10.))
        .find(|c| on.iter().all(|b| contrast(*c, *b) >= least))
        .unwrap_or(fg)
}

impl Colors {
    fn from_groups(g: &Groups) -> Option<Self> {
        let get = |group: &str, key: &str| g.get(&format!("Colors:{group}"))?.get(key).and_then(|v| color(v));
        let window = get("Window", "BackgroundNormal")?;
        let fg = get("Window", "ForegroundNormal")?;
        let dark = luminance(window) < luminance(fg);
        // One text color is used everywhere, so a part of the window that a
        // scheme gives another text color moves towards the window's.
        let surface = |c: Option<u32>| readable(c.unwrap_or(window), window, &[fg], 4.5_f32.min(contrast(window, fg)));
        let view = surface(get("View", "BackgroundNormal"));
        let header = surface(get("Header", "BackgroundNormal"));
        let button = surface(get("Button", "BackgroundNormal"));
        let accent = get("Selection", "BackgroundNormal")
            .or_else(|| get("View", "DecorationFocus"))
            .unwrap_or(0x3d_aee9);
        // A selection in the color of the window would not be seen.
        let others = [get("View", "DecorationFocus"), get("View", "ForegroundLink")];
        let accent = [Some(accent)]
            .into_iter()
            .chain(others)
            .flatten()
            .find(|c| contrast(*c, window) >= 2.)
            .unwrap_or(accent);
        let ends = if contrast(accent, 0xff_ffff) >= 3. { 0xff_ffff } else { 0x10_1418 };
        let accent_fg =
            get("Selection", "ForegroundNormal").filter(|c| contrast(*c, accent) >= 3.).unwrap_or(ends);
        let on = [window, view];
        let text = |key: &str, other: u32| readable(get("View", key).unwrap_or(other), fg, &on, 4.5);
        Some(Self {
            dark,
            window,
            fg,
            dim: readable(get("Window", "ForegroundInactive").unwrap_or(fg), fg, &on, 4.5),
            header,
            view,
            button,
            accent,
            accent_fg,
            link: text("ForegroundLink", accent),
            ok: text("ForegroundPositive", 0x27_ae60),
            warn: text("ForegroundNeutral", 0xf6_7400),
            error: text("ForegroundNegative", 0xda_4453),
        })
    }
}

fn built_in(id: &str) -> Option<Scheme> {
    let at = BUILT_IN.iter().position(|b| b.0 == id)?;
    let data = Files::get(&format!("{id}.colors"))?.data;
    let mut g = Groups::new();
    read_ini(std::str::from_utf8(&data).ok()?, &mut g);
    Some(Scheme {
        id: id.to_string(),
        name: g.get("General").and_then(|g| g.get("Name")).map_or_else(|| id.to_string(), Clone::clone),
        terminal: BUILT_IN[at].1,
        from_kde: at < FROM_KDE,
        colors: Colors::from_groups(&g)?,
    })
}
/// All themes that come with the program.
pub fn all() -> Vec<Scheme> {
    BUILT_IN.iter().filter_map(|b| built_in(b.0)).collect()
}
fn breeze(dark: bool) -> Scheme {
    built_in(if dark { "BreezeDark" } else { "BreezeLight" }).expect("Breeze is built in")
}

// ---- the desktop ------------------------------------------------------------------

/// What Plasma uses now.
#[derive(Clone, Default)]
struct Plasma {
    scheme: Option<Scheme>,
    font: Option<String>,
}
thread_local! {
    static THEME: RefCell<String> = RefCell::new(DESKTOP.into());
    static SIDEBAR_DRAG: Cell<bool> = const { Cell::new(true) };
    static PLASMA: RefCell<Plasma> = RefCell::default();
    static STAMPS: RefCell<Vec<Option<SystemTime>>> = const { RefCell::new(vec![]) };
    /// GNOME's accent color.
    static ACCENT: Cell<Option<u32>> = const { Cell::new(None) };
    static NOW: RefCell<Option<Scheme>> = const { RefCell::new(None) };
}

fn on_plasma() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d.eq_ignore_ascii_case("KDE")))
}
/// The files that hold Plasma's settings, the user's own last.
fn plasma_files() -> Vec<PathBuf> {
    let mut all = vec![PathBuf::from("/etc/xdg/kdeglobals")];
    if let Some(c) = dirs::config_dir() {
        all.extend([c.join("kdedefaults/kdeglobals"), c.join("kdeglobals")]);
    }
    all
}
fn plasma_from(g: &mut Groups) -> Plasma {
    let general = |g: &Groups, k: &str| g.get("General").and_then(|g| g.get(k)).cloned();
    let id = general(g, "ColorScheme").unwrap_or_default();
    // The first word of a Qt font is its family.
    let font = general(g, "font").and_then(|f| f.split(',').next().map(|f| f.trim().to_string()));
    let font = font.filter(|f| !f.is_empty());
    if !g.contains_key("Colors:Window") && !id.is_empty() && !id.contains('/') {
        let dirs = dirs::data_dir().into_iter().chain(["/usr/local/share".into(), "/usr/share".into()]);
        let file = dirs.map(|d| d.join(format!("color-schemes/{id}.colors"))).find(|p| p.exists());
        if let Some(t) = file.and_then(|f| std::fs::read_to_string(f).ok()) {
            let name = general(g, "ColorScheme");
            read_ini(&t, g);
            if let (Some(n), Some(g)) = (name, g.get_mut("General")) {
                g.insert("ColorScheme".into(), n);
            }
        }
    }
    let scheme = match Colors::from_groups(g) {
        Some(colors) => {
            let known = BUILT_IN.iter().find(|b| b.0 == id);
            Some(Scheme {
                terminal: known.map_or(if colors.dark { "Breeze" } else { "Breeze Light" }, |k| k.1),
                name: id.clone(),
                id,
                from_kde: true,
                colors,
            })
        }
        None => built_in(&id),
    };
    Plasma { scheme, font }
}
/// Reads the desktop's colors again. True when they may have changed.
pub fn read_desktop() -> bool {
    if !on_plasma() {
        return false;
    }
    let files = plasma_files();
    let stamps: Vec<_> = files.iter().map(|f| f.metadata().and_then(|m| m.modified()).ok()).collect();
    if STAMPS.with(|s| *s.borrow() == stamps) {
        return false;
    }
    STAMPS.with(|s| *s.borrow_mut() = stamps);
    let mut g = Groups::new();
    for f in files {
        if let Ok(t) = std::fs::read_to_string(f) {
            read_ini(&t, &mut g);
        }
    }
    let p = plasma_from(&mut g);
    PLASMA.with(|s| *s.borrow_mut() = p);
    true
}
/// Takes the accent color of a GNOME desktop.
pub fn read_accent() {
    if on_plasma() {
        return;
    }
    let out = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "accent-color"])
        .output();
    let name = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().replace('\'', "")).unwrap_or_default();
    ACCENT.set(match name.as_str() {
        "teal" => Some(0x21_90a4),
        "green" => Some(0x3a_944a),
        "yellow" => Some(0xc8_8800),
        "orange" => Some(0xed_5b00),
        "red" => Some(0xe6_2d42),
        "pink" => Some(0xd5_6199),
        "purple" => Some(0x91_41ac),
        "slate" => Some(0x6f_8396),
        _ => None,
    });
}
/// The font that Plasma uses for its windows.
pub fn desktop_font() -> Option<String> {
    PLASMA.with(|p| p.borrow().font.clone())
}
pub fn desktop_scheme(wish: ColorScheme, system_dark: bool) -> Scheme {
    let plasma = PLASMA.with(|p| p.borrow().scheme.clone());
    let dark = match wish {
        ColorScheme::System => plasma.as_ref().map_or(system_dark, |p| p.colors.dark),
        ColorScheme::Light => false,
        ColorScheme::Dark => true,
    };
    plasma.filter(|p| p.colors.dark == dark).unwrap_or_else(|| {
        let mut s = breeze(dark);
        if let Some(a) = ACCENT.get() {
            s.colors.accent = a;
            s.colors.accent_fg = 0xff_ffff;
            s.colors.link = readable(a, s.colors.fg, &[s.colors.window, s.colors.view], 4.5);
        }
        s
    })
}

// ---- the choice -------------------------------------------------------------------

/// Putter's own settings, kept apart from RustConn's `config.toml`.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Saved {
    theme: String,
    /// RustConn has this too, but off unless asked for, and saved as such.
    sidebar_drag: bool,
}
impl Default for Saved {
    fn default() -> Self {
        Saved { theme: DESKTOP.into(), sidebar_drag: true }
    }
}
fn file() -> Option<PathBuf> {
    rustconn_core::config::rustconn_config_dir().map(|d| d.join("putter.json"))
}
pub fn load() {
    let saved = file().and_then(|f| std::fs::read(f).ok()).and_then(|t| serde_json::from_slice::<Saved>(&t).ok());
    let s = saved.unwrap_or_default();
    SIDEBAR_DRAG.set(s.sidebar_drag);
    if built_in(&s.theme).is_some() {
        THEME.with(|t| *t.borrow_mut() = s.theme);
    }
}
fn save() -> std::io::Result<()> {
    let Some(f) = file() else { return Ok(()) };
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let text = serde_json::to_vec_pretty(&Saved { theme: chosen(), sidebar_drag: sidebar_drag() })?;
    let part = f.with_extension("json.part");
    std::fs::write(&part, text)?;
    std::fs::rename(part, f)
}
pub fn chosen() -> String {
    THEME.with(|t| t.borrow().clone())
}
/// The name of the chosen theme, as it is shown. None is the desktop's.
pub fn chosen_name() -> Option<String> {
    built_in(&chosen()).map(|s| s.name)
}
/// Uses a theme from now on.
pub fn choose(id: &str) -> std::io::Result<()> {
    THEME.with(|t| *t.borrow_mut() = id.to_string());
    save()
}
/// Whether the edge of the sidebar can be dragged.
pub fn sidebar_drag() -> bool {
    SIDEBAR_DRAG.get()
}
pub fn set_sidebar_drag(on: bool) -> std::io::Result<()> {
    SIDEBAR_DRAG.set(on);
    save()
}
/// Works out which scheme applies.
pub fn update(wish: ColorScheme, system_dark: bool) -> Colors {
    let s = built_in(&chosen()).unwrap_or_else(|| desktop_scheme(wish, system_dark));
    let c = s.colors;
    NOW.with(|n| *n.borrow_mut() = Some(s));
    c
}
/// The colors of a terminal theme. "Follow System" goes with the interface.
pub fn terminal(name: &str) -> TerminalTheme {
    if name == FOLLOW_SYSTEM_THEME {
        let own = NOW.with(|n| n.borrow().as_ref().map(|s| s.terminal));
        if let Some(t) = own.and_then(TerminalTheme::by_name) {
            return t;
        }
    }
    TerminalTheme::resolve(name, crate::ui::is_dark())
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;

    use super::*;

    #[test]
    fn every_file_is_listed_and_has_a_terminal_theme() {
        let all = all();
        assert_eq!(all.len(), BUILT_IN.len());
        assert_eq!(Files::iter().filter(|f| f.ends_with(".colors")).count(), BUILT_IN.len());
        let light = |c: &rustconn_core::terminal_themes::Color| c.r + c.g + c.b;
        let wrong: Vec<_> = all
            .iter()
            .filter(|s| {
                TerminalTheme::by_name(s.terminal)
                    .is_none_or(|t| (light(&t.background) < light(&t.foreground)) != s.colors.dark)
            })
            .map(|s| (&s.id, s.terminal))
            .collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }
    #[test]
    fn text_can_be_read_in_every_theme() {
        let mut wrong = vec![];
        for s in all() {
            let c = s.colors;
            let mut check = |what: &str, a: u32, b: u32, least: f32| {
                let got = contrast(a, b);
                if got < least {
                    wrong.push(format!("{}: {what} {a:06x} on {b:06x} is {got:.1}", s.id));
                }
            };
            for bg in [c.window, c.view, c.header, c.button] {
                check("text", c.fg, bg, 4.5);
            }
            for bg in [c.window, c.view] {
                for t in [c.dim, c.link, c.ok, c.warn, c.error] {
                    check("mark", t, bg, 4.4);
                }
            }
            check("on accent", c.accent_fg, c.accent, 2.9);
            check("accent", c.accent, c.window, 1.3);
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
    #[test]
    fn plasma_settings_are_read() {
        let mut g = Groups::new();
        read_ini("[General]\nColorScheme=Nope\nfont=Noto Sans,10,-1,5\n[Colors:Window]\nBackgroundNormal=1,2,3\nForegroundNormal=9,9,9", &mut g);
        // The user's own file comes later and wins.
        read_ini("[Colors:Window]\nForegroundNormal=#fafafa\n[Colors:Selection]\nBackgroundNormal=200,0,0", &mut g);
        let p = plasma_from(&mut g);
        let s = p.scheme.unwrap();
        assert_eq!((s.colors.window, s.colors.fg, s.colors.accent), (0x01_0203, 0xfa_fafa, 0xc8_0000));
        assert_eq!((s.terminal, p.font.as_deref()), ("Breeze", Some("Noto Sans")));
        let mut g = Groups::new();
        read_ini("[General]\nColorScheme=BreezeLight", &mut g);
        assert!(!plasma_from(&mut g).scheme.unwrap().colors.dark);
    }
    #[test]
    fn settings_of_the_first_version_are_read() {
        let s: Saved = serde_json::from_str(r#"{"theme":"Sweet"}"#).unwrap();
        assert!(s.sidebar_drag && s.theme == "Sweet");
    }
    #[test]
    fn broken_colors_are_refused() {
        for v in ["", "1,2", "1,2,300", "#12345", "a,b,c"] {
            assert_eq!(color(v), None, "{v}");
        }
        assert_eq!(color("1, 2, 3"), Some(0x01_0203));
    }
}
