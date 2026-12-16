//! Local themes. Only metadata crosses the Tauri bridge when saving or switching.
//! Identical backgrounds and fonts share a content-addressed, immutable copy.
use super::{
    appearance_directory, font_kind, picture_kind, FONT_FILES, MAX_FONT_BYTES, MAX_PICTURE_BYTES,
    PICTURE_FILES,
};
use crate::storage::skins::{atomic_write_regular, read_regular_file_limited};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::AppHandle;

pub(super) static FILES: Mutex<()> = Mutex::new(());
const INDEX: &str = "library.json";
const MAX_INDEX: u64 = 4 * 1024 * 1024;
type Settings = BTreeMap<String, Option<String>>;
type Result<T> = std::result::Result<T, String>;

const GRADIENTS: [(&str, &str, &str); 9] = [
    (
        "rainbow",
        "Радуга",
        "#ff7188 #ffcb60 #a9fb83 #54ecff #9991ff #ff81e6",
    ),
    (
        "aurora",
        "Северное сияние",
        "#65ffd0 #52dfff #9380ff #e69bff",
    ),
    ("sunset", "Закат", "#ff8858 #ffe17c #ff7b99 #cb7aff"),
    ("ice", "Лёд", "#57baff #b9f5ff #f4ffff #69deff"),
    ("orchid", "Орхидея", "#b490ff #ff86ef #ffd1ef #d278ff"),
    ("forest", "Мята", "#56dfac #abff86 #ddffb4 #59f6cf"),
    ("ember", "Пламя", "#ff5364 #ff9a42 #ffe77a #ff994d"),
    ("gold", "Золото", "#de9e37 #ffda70 #fff6cf #f5bc50"),
    ("neon", "Неон", "#00e9ff #8876ff #ff52d4 #a976ff"),
];

type Gradient = (&'static str, &'static str, String);

#[derive(Serialize)]
pub struct Effects {
    gradients: Vec<Gradient>,
    snow: Vec<Flake>,
}

#[derive(Serialize)]
struct Flake {
    left: f32,
    size: f32,
    opacity: f32,
    duration: f32,
    delay: f32,
    drift: f32,
}

// Spread the starts horizontally and stagger their phases. Send the layout
// once per session. CSS moves the particles without a JS or IPC frame loop.
#[tauri::command]
pub fn appearance_effects() -> Effects {
    let snow = (0..36)
        .map(|i| {
            let bytes = uuid::Uuid::new_v4().into_bytes();
            let unit = |index: usize| bytes[index] as f32 / 255.0;
            let size = 1.5 + 2.5 * unit(0);
            let duration = (44.0 + 14.0 * unit(1)) / size;
            Flake {
                left: (i as f32 + unit(2)) * (100.0 / 36.0),
                size,
                opacity: 0.16 + 0.27 * unit(3),
                duration,
                delay: -duration * unit(4),
                drift: 140.0 * unit(5) - 70.0,
            }
        })
        .collect();
    Effects {
        gradients: nickname_gradients(),
        snow,
    }
}

fn nickname_gradients() -> Vec<Gradient> {
    GRADIENTS
        .iter()
        .map(|&(id, name, stops)| {
            let start = stops.split_whitespace().next().unwrap();
            let colors = stops.replace(' ', ", ");
            (
                id,
                name,
                format!("linear-gradient(90deg, {colors}, {colors}, {start})"),
            )
        })
        .collect()
}

// The webview already uses these keys for the current 1.9.4 appearance.
// Never store or restore arbitrary webview keys, account IDs or launch options.
fn validate(values: &Settings) -> Result<[String; 4]> {
    let mut colors = ["#0f1011", "#161719", "#f7f8f8", "#4593ff"].map(String::from);
    for (key, value) in values {
        let s = value.as_deref().unwrap_or_default();
        let valid = match key.as_str() {
            "appearance_colors" => {
                if value.is_some() {
                    let palette: BTreeMap<String, String> =
                        serde_json::from_str(s).map_err(|e| e.to_string())?;
                    if palette.len() != 4 {
                        return Err("Invalid palette".into());
                    }
                    for (i, key) in ["bg", "panel", "text", "accent"].iter().enumerate() {
                        let c = palette.get(*key).ok_or("Missing color")?;
                        if !c.starts_with('#')
                            || c.len() != 7
                            || !c[1..].bytes().all(|b| b.is_ascii_hexdigit())
                        {
                            return Err("Invalid color".into());
                        }
                        colors[i] = c.clone();
                    }
                }
                true
            }
            "appearance_font_name" | "home_picture_name" => s.len() <= 1024,
            "home_picture_blur" => value.is_none() || s.parse::<u8>().is_ok_and(|v| v <= 100),
            "home_picture_fit" => value.is_none() || matches!(s, "cover" | "contain" | "stretch"),
            "skin_motion" => value.is_none() || matches!(s, "0" | "15" | "30" | "60"),
            "home_show_skin" | "home_show_stats" | "home_custom" | "look_rgb" | "look_snow" => {
                value.is_none() || matches!(s, "true" | "false")
            }
            "look_gradient" => value.is_none() || GRADIENTS.iter().any(|g| g.0 == s),
            _ => false,
        };
        if !valid {
            return Err("Invalid appearance setting".into());
        }
    }
    Ok(colors)
}

#[derive(Serialize, Deserialize)]
struct Theme {
    id: String,
    name: String,
    settings: Settings,
    font: Option<String>,
    picture: Option<String>,
}

#[derive(Serialize)]
pub struct Summary {
    id: String,
    name: String,
    colors: [String; 4],
}

impl Theme {
    fn hashes(&self) -> impl Iterator<Item = &str> {
        self.font
            .iter()
            .chain(self.picture.iter())
            .map(String::as_str)
    }
}

fn asset_path(dir: &Path, hash: &str) -> Result<PathBuf> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid file ID".into());
    }
    Ok(dir.join(format!("{hash}.bin")))
}

fn copy_to_library(dir: &Path, bytes: Option<&[u8]>) -> Result<Option<String>> {
    let Some(bytes) = bytes else { return Ok(None) };
    let hash = hex::encode(Sha256::digest(bytes));
    let path = asset_path(dir, &hash)?;
    if read_regular_file_limited(&path, MAX_PICTURE_BYTES as u64)?.as_deref() != Some(bytes) {
        atomic_write_regular(&path, bytes)?;
    }
    Ok(Some(hash))
}

fn read_asset(dir: &Path, hash: Option<&str>, limit: usize) -> Result<Option<Vec<u8>>> {
    let Some(hash) = hash else { return Ok(None) };
    let data = read_regular_file_limited(&asset_path(dir, hash)?, limit as u64)?
        .ok_or("Missing theme file")?;
    if hex::encode(Sha256::digest(&data)) != hash {
        return Err("Damaged theme file".into());
    }
    Ok(Some(data))
}

fn active(dir: &Path, names: &[&str], limit: usize) -> Result<Option<Vec<u8>>> {
    for name in names {
        if let Some(data) = read_regular_file_limited(&dir.join(name), limit as u64)? {
            return Ok(Some(data));
        }
    }
    Ok(None)
}

struct Assets {
    font: Option<Vec<u8>>,
    picture: Option<Vec<u8>>,
}

impl Assets {
    fn current(dir: &Path) -> Result<Self> {
        Ok(Self {
            font: active(dir, &FONT_FILES, MAX_FONT_BYTES)?,
            picture: active(dir, &PICTURE_FILES, MAX_PICTURE_BYTES)?,
        })
    }

    fn install(&self, dir: &Path) -> Result<()> {
        // Check both signatures before changing either active file.
        let font = self
            .font
            .as_deref()
            .map(|b| font_kind(b).ok_or("Invalid font"))
            .transpose()?;
        let picture = self
            .picture
            .as_deref()
            .map(|b| picture_kind(b).ok_or("Invalid picture"))
            .transpose()?;
        for (names, data, kind) in [
            (FONT_FILES.as_slice(), self.font.as_deref(), font),
            (PICTURE_FILES.as_slice(), self.picture.as_deref(), picture),
        ] {
            if let (Some(bytes), Some((name, _))) = (data, kind) {
                atomic_write_regular(&dir.join(name), bytes)?;
            }
            for &name in names {
                if Some(name) != kind.map(|k| k.0) {
                    super::remove_files(dir, &[name])?;
                }
            }
        }
        Ok(())
    }
}

struct Library {
    root: PathBuf,
    dir: PathBuf,
    themes: Vec<Theme>,
}

impl Library {
    fn open(root: PathBuf) -> Result<Self> {
        let dir = crate::path_safety::child_directory(&root, &["themes"], true)
            .map_err(|e| e.to_string())?;
        let themes = match read_regular_file_limited(&dir.join(INDEX), MAX_INDEX)? {
            Some(data) => serde_json::from_slice::<Vec<Theme>>(&data).map_err(|e| e.to_string())?,
            None => Vec::new(),
        };
        Ok(Self { root, dir, themes })
    }

    fn find(&self, id: &str) -> Result<usize> {
        self.themes
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| "Unknown theme".into())
    }

    fn commit(&self, replaced: Option<Theme>) -> Result<()> {
        let data = serde_json::to_vec(&self.themes).map_err(|e| e.to_string())?;
        if data.len() as u64 > MAX_INDEX {
            return Err("Theme library is full".into());
        }
        atomic_write_regular(&self.dir.join(INDEX), &data)?;
        if let Some(old) = replaced {
            for hash in old.hashes() {
                if !self.themes.iter().any(|t| t.hashes().any(|h| h == hash)) {
                    if let Ok(path) = asset_path(&self.dir, hash) {
                        let _ = fs::remove_file(path);
                    }
                }
            }
        }
        Ok(())
    }

    fn save(&mut self, id: Option<String>, name: String, settings: Option<Settings>) -> Result<()> {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 48 || name.chars().any(char::is_control) {
            return Err("Введи название оформления.".into());
        }
        let index = id.as_deref().map(|v| self.find(v)).transpose()?;
        if self
            .themes
            .iter()
            .any(|t| Some(&t.id) != id.as_ref() && t.name.to_lowercase() == name.to_lowercase())
        {
            return Err("Такое название уже есть.".into());
        }
        let Some(settings) = settings else {
            self.themes[index.ok_or("Missing theme ID")?].name = name;
            return self.commit(None);
        };
        validate(&settings)?;
        let assets = Assets::current(&self.root)?;
        let theme = Theme {
            id: id.unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string()),
            name,
            settings,
            font: copy_to_library(&self.dir, assets.font.as_deref())?,
            picture: copy_to_library(&self.dir, assets.picture.as_deref())?,
        };
        let old = match index {
            Some(i) => Some(std::mem::replace(&mut self.themes[i], theme)),
            None => {
                self.themes.push(theme);
                None
            }
        };
        self.commit(old)
    }

    fn apply(&self, id: &str) -> Result<Settings> {
        let theme = &self.themes[self.find(id)?];
        validate(&theme.settings)?;
        let next = Assets {
            font: read_asset(&self.dir, theme.font.as_deref(), MAX_FONT_BYTES)?,
            picture: read_asset(&self.dir, theme.picture.as_deref(), MAX_PICTURE_BYTES)?,
        };
        let previous = Assets::current(&self.root)?;
        if let Err(e) = next.install(&self.root) {
            previous
                .install(&self.root)
                .map_err(|_| "Не удалось восстановить все настройки оформления.")?;
            return Err(e);
        }
        Ok(theme.settings.clone())
    }

    fn remove(&mut self, id: &str) -> Result<()> {
        let index = self.find(id)?;
        let old = self.themes.remove(index);
        self.commit(Some(old))
    }
}

async fn with_library<T: Send + 'static>(
    app: AppHandle,
    action: impl FnOnce(Library) -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = FILES.lock().map_err(|e| e.to_string())?;
        action(Library::open(appearance_directory(&app)?)?)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_themes(app: AppHandle) -> Result<Vec<Summary>> {
    with_library(app, |mut library| {
        library.themes.sort_by_cached_key(|t| t.name.to_lowercase());
        library
            .themes
            .into_iter()
            .map(|theme| {
                Ok(Summary {
                    id: theme.id,
                    name: theme.name,
                    colors: validate(&theme.settings)?,
                })
            })
            .collect()
    })
    .await
}

#[tauri::command]
pub async fn save_theme(
    app: AppHandle,
    id: Option<String>,
    name: String,
    settings: Option<Settings>,
) -> Result<()> {
    with_library(app, move |mut library| library.save(id, name, settings)).await
}

#[tauri::command]
pub async fn apply_theme(app: AppHandle, id: String) -> Result<Settings> {
    with_library(app, move |library| library.apply(&id)).await
}

#[tauri::command]
pub async fn delete_theme(app: AppHandle, id: String) -> Result<()> {
    with_library(app, move |mut library| library.remove(&id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch() -> Scratch {
        let path = std::env::temp_dir().join(format!("cl-theme-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Scratch(path)
    }

    #[test]
    fn snow_starts_in_view_at_different_depths() {
        let effects = appearance_effects();
        assert_eq!(effects.snow.len(), 36);
        for f in effects.snow {
            assert!((0.0..=100.0).contains(&f.left));
            assert!((-f.duration..=0.0).contains(&f.delay));
            assert!(f.opacity < 0.5 && f.size <= 4.0);
        }
    }

    #[test]
    fn native_themes_survive_restart_and_share_files() {
        let tmp = scratch();
        let mut library = Library::open(tmp.0.clone()).unwrap();
        let font = b"wOF2-test";
        let picture = [255, 216, 255, 0];
        fs::write(tmp.0.join("font.woff2"), font).unwrap();
        fs::write(tmp.0.join("home-picture.jpg"), picture).unwrap();
        let settings = Settings::from([
            ("look_rgb".into(), Some("true".into())),
            ("look_snow".into(), Some("true".into())),
            ("look_gradient".into(), Some("ice".into())),
            ("home_picture_blur".into(), Some("42".into())),
        ]);
        for name in ["Зима", "Лёд"] {
            library
                .save(None, name.into(), Some(settings.clone()))
                .unwrap();
        }
        assert!(library
            .save(None, "  зИМА ".into(), Some(settings.clone()))
            .is_err());
        assert_eq!(library.themes[0].picture, library.themes[1].picture);
        let id = library.themes[0].id.clone();
        let id2 = library.themes[1].id.clone();
        library.remove(&id2).unwrap();
        library.save(Some(id.clone()), "Снег".into(), None).unwrap();
        drop(library);

        fs::remove_file(tmp.0.join("font.woff2")).unwrap();
        fs::remove_file(tmp.0.join("home-picture.jpg")).unwrap();
        fs::write(tmp.0.join("font.ttf"), b"true-second").unwrap();
        let mut library = Library::open(tmp.0.clone()).unwrap();
        assert_eq!(library.themes[0].name, "Снег");
        assert_eq!(library.apply(&id).unwrap(), settings);
        assert_eq!(fs::read(tmp.0.join("font.woff2")).unwrap(), font);
        assert!(!tmp.0.join("font.ttf").exists());
        assert_eq!(fs::read(tmp.0.join("home-picture.jpg")).unwrap(), picture);
        library
            .save(Some(id.clone()), "Снег".into(), Some(Settings::new()))
            .unwrap();
        assert_eq!(library.apply(&id).unwrap(), Settings::new());
        library.remove(&id).unwrap();
        assert_eq!(fs::read_dir(library.dir).unwrap().count(), 1);
        assert_eq!(fs::read(tmp.0.join("font.woff2")).unwrap(), font);
    }

    #[test]
    fn corrupt_asset_does_not_replace_active_look() {
        let tmp = scratch();
        let mut library = Library::open(tmp.0.clone()).unwrap();
        fs::write(tmp.0.join("font.ttf"), b"true-one").unwrap();
        library
            .save(None, "A".into(), Some(Settings::new()))
            .unwrap();
        let theme = &library.themes[0];
        fs::write(
            asset_path(&library.dir, theme.font.as_ref().unwrap()).unwrap(),
            b"true-bad",
        )
        .unwrap();
        fs::write(tmp.0.join("font.ttf"), b"true-live").unwrap();
        assert!(library.apply(&theme.id).is_err());
        assert_eq!(fs::read(tmp.0.join("font.ttf")).unwrap(), b"true-live");
    }

    #[test]
    fn only_appearance_settings_and_known_gradients_are_accepted() {
        let gradients = nickname_gradients();
        assert!(gradients.len() >= 9);
        let mut distinct = std::collections::BTreeSet::new();
        for (id, _, css) in gradients {
            assert!(distinct.insert(css));
            validate(&Settings::from([("look_gradient".into(), Some(id.into()))])).unwrap();
        }
        for (key, value) in [
            ("look_gradient", "other"),
            ("game_dir", "x"),
            ("home_picture_blur", "180"),
            ("appearance_colors", "{}"),
            ("look_snow", "yes"),
        ] {
            assert!(validate(&Settings::from([(key.into(), Some(value.into()))])).is_err());
        }
        assert!(asset_path(Path::new("."), "../../other").is_err());
    }
}
