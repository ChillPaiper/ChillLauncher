//! CurseForge's publisher key is held by our gateway, never by a launcher.
use super::*;
use std::collections::VecDeque;
use std::time::Duration;

const ORIGIN: &str = "https://download.chillpaiper.ru/mirror/v1/curseforge";

// Keep the public host for DNS resolution, SNI, certificate verification and
// the existing download URL allowlist so VPS IP migrations need no rebuild.
pub(super) fn gateway() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .no_proxy()
}

fn client() -> Result<reqwest::Client, String> {
    gateway()
        .user_agent(concat!("ChillLauncher/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "Не удалось подключить CurseForge".into())
}
async fn api<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<T, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "Не удалось подключиться к CurseForge".to_string())?;
    if !response.status().is_success() {
        return Err(if response.status().as_u16() == 503 {
            "Каталог CurseForge временно недоступен"
        } else {
            "CurseForge не смог выдать файл или данные проекта"
        }
        .into());
    }
    if response
        .content_length()
        .is_some_and(|size| size > 4 * 1024 * 1024)
    {
        return Err("Слишком большой ответ CurseForge".into());
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk.map_err(|_| "Ошибка чтения CurseForge".to_string())?);
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("Слишком большой ответ CurseForge".into());
        }
    }
    serde_json::from_slice(&bytes).map_err(|_| "Неверный ответ CurseForge".into())
}
fn loader_id(loader: &str) -> Result<&'static str, String> {
    match loader {
        "forge" => Ok("1"),
        "fabric" => Ok("4"),
        "neoforge" => Ok("6"),
        _ => Err("Выбери Fabric, Forge или NeoForge".into()),
    }
}
#[derive(Deserialize)]
struct Response<T> {
    data: T,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    id: u64,
    mod_id: u64,
    game_id: u64,
    is_available: bool,
    file_name: String,
    file_length: u64,
    #[serde(default)]
    release_type: u8,
    hashes: Vec<FileHash>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}
#[derive(Clone, Deserialize)]
struct FileHash {
    value: String,
    algo: u8,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    mod_id: u64,
    relation_type: u8,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    id: u64,
    game_id: u64,
    class_id: Option<u64>,
    allow_mod_distribution: Option<bool>,
}

fn file_url(file: &File) -> String {
    format!("{ORIGIN}/download/{}/{}", file.mod_id, file.id)
}
fn hash(file: &File) -> Result<String, String> {
    file.hashes
        .iter()
        .find(|hash| {
            hash.algo == 1
                && hash.value.len() == 40
                && hash.value.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .map(|hash| hash.value.to_lowercase())
        .ok_or_else(|| "CurseForge не предоставил SHA1 файла".into())
}
fn validate_file(file: &File, mod_id: u64) -> Result<(), String> {
    if file.mod_id != mod_id
        || file.id == 0
        || file.game_id != 432
        || !file.is_available
        || file.file_length == 0
        || file.file_length > MAX_CONTENT_SIZE
    {
        return Err("Этот файл недоступен на CurseForge".into());
    }
    hash(file)?;
    Ok(())
}
async fn allowed_project(client: &reqwest::Client, id: u64) -> Result<Project, String> {
    if id == 0 || id >= 1 << 32 {
        return Err("Неверный проект CurseForge".into());
    }
    let result: Response<Project> =
        api(client, format!("{ORIGIN}/mods/{id}").parse().unwrap()).await?;
    if result.data.id != id || result.data.game_id != 432 {
        return Err("Это не проект Minecraft".into());
    }
    if result.data.allow_mod_distribution == Some(false) {
        return Err(
            "Автор разрешает загрузку только через CurseForge. Открой страницу проекта.".into(),
        );
    }
    Ok(result.data)
}
async fn exact_file(client: &reqwest::Client, mod_id: u64, file_id: u64) -> Result<File, String> {
    allowed_project(client, mod_id).await?;
    let result: Response<File> = api(
        client,
        format!("{ORIGIN}/mods/{mod_id}/files/{file_id}")
            .parse()
            .unwrap(),
    )
    .await?;
    validate_file(&result.data, mod_id)?;
    if result.data.id != file_id {
        return Err("CurseForge вернул другой файл".into());
    }
    Ok(result.data)
}
async fn compatible_file(
    client: &reqwest::Client,
    mod_id: u64,
    version: &str,
    loader: &str,
    category: &str,
) -> Result<File, String> {
    let project = allowed_project(client, mod_id).await?;
    let class = match category {
        "plugins" => 5,
        "mods" => 6,
        "resourcepacks" => 12,
        "maps" => 17,
        "modpacks" => 4471,
        "shaders" => 6552,
        _ => return Err("Категория CurseForge не поддерживается".into()),
    };
    if project.class_id != Some(class) {
        return Err("Тип проекта CurseForge не совпадает с выбранной категорией".into());
    }
    let mut url: reqwest::Url = format!("{ORIGIN}/mods/{mod_id}/files").parse().unwrap();
    if category != "maps" && !version.is_empty() {
        url.query_pairs_mut().append_pair("gameVersion", version);
    }
    if ["mods", "modpacks"].contains(&category) {
        url.query_pairs_mut()
            .append_pair("modLoaderType", loader_id(loader)?);
    }
    let mut response: Response<Vec<File>> = api(client, url).await?;
    if category == "plugins" {
        // Prefer stable files without changing ordering within each release tier.
        response.data.sort_by_key(|file| file.release_type != 1);
    }
    let loader_label = match loader {
        "forge" => "Forge",
        "fabric" => "Fabric",
        "neoforge" => "NeoForge",
        _ => "",
    };
    response
        .data
        .into_iter()
        .find(|file| {
            validate_file(file, mod_id).is_ok()
                && (category != "plugins" || file.file_name.ends_with(".jar"))
                && (category == "maps"
                    || version.is_empty()
                    || file.game_versions.iter().any(|v| v == version))
                && (category != "mods"
                    || file
                        .game_versions
                        .iter()
                        .any(|v| v.eq_ignore_ascii_case(loader_label)))
        })
        .ok_or_else(|| {
            format!("На CurseForge нет совместимого файла для Minecraft {version} ({loader})")
        })
}

#[tauri::command]
pub async fn search_curseforge(
    query: String,
    category: String,
    minecraft_version: Option<String>,
    loader: Option<String>,
) -> Result<serde_json::Value, String> {
    let class = match category.as_str() {
        "plugins" => {
            let platform = loader.as_deref().unwrap_or_default();
            let version = minecraft_version.as_deref().unwrap_or_default();
            let id = format!("{platform}-{version}");
            plugin_server(&id, Some(version), Some(platform))?;
            "5"
        }
        "mods" => "6",
        "resourcepacks" => "12",
        "maps" => "17",
        "modpacks" => "4471",
        "shaders" => "6552",
        _ => return Err("Категория CurseForge не поддерживается".into()),
    };
    let mut url: reqwest::Url = format!("{ORIGIN}/mods/search").parse().unwrap();
    url.query_pairs_mut()
        .append_pair("classId", class)
        .append_pair("searchFilter", &query);
    if category != "maps" {
        if let Some(version) = minecraft_version {
            url.query_pairs_mut().append_pair("gameVersion", &version);
        }
    }
    if ["mods", "modpacks"].contains(&category.as_str()) {
        url.query_pairs_mut()
            .append_pair("modLoaderType", loader_id(loader.as_deref().unwrap_or(""))?);
    }
    api(&client()?, url).await
}

#[tauri::command]
pub async fn install_curseforge(
    app: AppHandle,
    operation_id: String,
    game_dir: String,
    project_id: u64,
    category: String,
    minecraft_version: String,
    loader: String,
    subfolder: Option<String>,
    title: Option<String>,
) -> Result<(), String> {
    static INSTALL: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    let _install = INSTALL
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    if category == "plugins" {
        plugin_server(
            subfolder.as_deref().unwrap_or_default(),
            Some(&minecraft_version),
            Some(&loader),
        )?;
    }
    let client = client()?;
    let root_file =
        compatible_file(&client, project_id, &minecraft_version, &loader, &category).await?;
    if category != "mods" {
        let plugin_hash = (category == "plugins")
            .then(|| hash(&root_file))
            .transpose()?;
        return super::download_mod_file(
            app,
            Some(operation_id),
            game_dir,
            file_url(&root_file),
            root_file.file_name,
            if category == "modpacks" {
                title
            } else {
                subfolder
            },
            Some(category),
            Some(minecraft_version),
            Some(loader),
            plugin_hash,
        )
        .await;
    }
    let reporter = ContentProgressReporter {
        app,
        operation_id,
        category: category.clone(),
    };
    reporter.stage("prepare", "Поиск обязательных зависимостей CurseForge");
    let game_path = validated_game_path(&game_dir, true)?;
    let target = resolve_content_dir(&game_dir, Some("mods"), subfolder.as_deref())?;
    let target_relative = target
        .strip_prefix(&game_path)
        .map_err(|_| "Неверная папка модов")?;
    let unique = uuid::Uuid::new_v4().as_u128();
    let staging = game_path.join(format!(".chilllauncher-curseforge-{unique}"));
    fs::create_dir(&staging).map_err(|e| e.to_string())?;
    let _cleanup = TemporaryTree(staging.clone());
    let mut queue = VecDeque::from([root_file]);
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    while let Some(file) = queue.pop_front() {
        if !seen.insert(file.mod_id) {
            continue;
        }
        if seen.len() > 64 {
            return Err("Слишком много зависимостей CurseForge".into());
        }
        for dependency in &file.dependencies {
            if dependency.relation_type == 3 && !seen.contains(&dependency.mod_id) {
                queue.push_back(
                    compatible_file(
                        &client,
                        dependency.mod_id,
                        &minecraft_version,
                        &loader,
                        "mods",
                    )
                    .await?,
                );
            }
        }
        files.push(file);
    }
    let mut paths = Vec::new();
    let mut total = 0;
    for (index, file) in files.iter().enumerate() {
        let name = validate_filename(&file.file_name, Some("mods"))?;
        let relative = target_relative
            .join(name)
            .to_string_lossy()
            .replace('\\', "/");
        if paths.contains(&relative) {
            return Err("В зависимостях есть повторяющиеся имена файлов".into());
        }
        let dest = safe_join(&staging, Path::new(&relative))?;
        fs::create_dir_all(dest.parent().ok_or("Неверная папка модов")?)
            .map_err(|e| e.to_string())?;
        let response = client
            .get(file_url(file))
            .send()
            .await
            .map_err(|_| "Ошибка скачивания CurseForge")?;
        if !response.status().is_success() {
            return Err(format!("Не удалось скачать {}", file.file_name));
        }
        let result = response_to_hashed_file(
            response,
            &dest,
            MAX_CONTENT_SIZE,
            Some(StreamProgress {
                reporter: &reporter,
                phase: "files",
                message: "Скачивание мода и зависимостей",
                current_file: name,
                files_done: index,
                files_total: files.len(),
            }),
        )
        .await?;
        if result.size != file.file_length || result.sha1 != hash(file)? {
            return Err(format!("Проверка файла {name} не пройдена"));
        }
        total += result.size;
        if total > MAX_EXTRACTED_SIZE {
            return Err("Моды превышают лимит размера".into());
        }
        let existing = safe_join(&game_path, Path::new(&relative))?;
        if existing.exists() {
            if file_sha512(&existing)? == result.sha512 {
                continue;
            }
            return Err(format!("В папке уже есть другой файл {name}. Удали его через «Установленные» перед заменой."));
        }
        paths.push(relative);
    }
    reporter.stage("install", "Установка мода и зависимостей");
    let committed = commit_modpack_files(&game_path, &staging, &paths, unique)?;
    finish_modpack_commit(&committed)?;
    reporter.stage("done", "Мод и зависимости установлены");
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    minecraft: PackMinecraft,
    manifest_type: String,
    manifest_version: u32,
    name: String,
    version: String,
    files: Vec<PackFile>,
    overrides: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackMinecraft {
    version: String,
    mod_loaders: Vec<PackLoader>,
}
#[derive(Deserialize)]
struct PackLoader {
    id: String,
    primary: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackFile {
    #[serde(rename = "projectID")]
    project_id: u64,
    #[serde(rename = "fileID")]
    file_id: u64,
    required: bool,
}

pub(super) async fn pack_index(
    bytes: &[u8],
    expected_version: Option<&str>,
    expected_loader: Option<&str>,
) -> Result<(ModrinthIndex, String), String> {
    let manifest: Manifest =
        serde_json::from_slice(bytes).map_err(|_| "Неверный manifest.json CurseForge")?;
    if manifest.manifest_type != "minecraftModpack"
        || manifest.manifest_version != 1
        || manifest.files.len() > 1500
        || !safe_relative_path(Path::new(&manifest.overrides))
    {
        return Err("Неподдерживаемый модпак CurseForge".into());
    }
    if expected_version.is_some_and(|v| v != manifest.minecraft.version) {
        return Err("Версия Minecraft модпака не совпадает с выбранной".into());
    }
    let primary = manifest
        .minecraft
        .mod_loaders
        .iter()
        .find(|l| l.primary)
        .or(manifest.minecraft.mod_loaders.first())
        .ok_or("В модпаке не указан загрузчик")?;
    let loader_value = primary.id.replace("fabric-loader-", "fabric-");
    let (loader, loader_version) = loader_value
        .split_once('-')
        .ok_or("Неверный загрузчик модпака")?;
    let normalized = match loader {
        "forge" => "forge",
        "fabric" | "fabric-loader" => "fabric",
        "neoforge" => "neoforge",
        _ => return Err("Загрузчик модпака не поддерживается".into()),
    };
    if expected_loader.is_some_and(|l| l != normalized) {
        return Err("Загрузчик модпака не совпадает с выбранным".into());
    }
    let mut dependencies = HashMap::new();
    dependencies.insert(
        "minecraft".into(),
        serde_json::Value::String(manifest.minecraft.version),
    );
    dependencies.insert(
        if normalized == "fabric" {
            "fabric-loader"
        } else {
            normalized
        }
        .into(),
        serde_json::Value::String(loader_version.into()),
    );
    let client = client()?;
    let mut files = Vec::new();
    for reference in manifest.files.into_iter().filter(|file| file.required) {
        let file = exact_file(&client, reference.project_id, reference.file_id).await?;
        let project = allowed_project(&client, reference.project_id).await?;
        let (category, folder) = match project.class_id {
            Some(6) => ("mods", "mods"),
            Some(12) => ("resourcepacks", "resourcepacks"),
            Some(6552) => ("shaders", "shaderpacks"),
            _ => return Err("Модпак содержит неподдерживаемый тип файла".into()),
        };
        let name = validate_filename(&file.file_name, Some(category))?;
        files.push(ModrinthIndexFile {
            path: format!("{folder}/{name}"),
            downloads: vec![file_url(&file)],
            hashes: ModrinthIndexHashes {
                sha1: hash(&file)?,
                sha512: String::new(),
            },
            file_size: Some(file.file_length),
            env: None,
        });
    }
    Ok((
        ModrinthIndex {
            name: manifest.name,
            version_id: manifest.version,
            summary: None,
            files,
            dependencies,
        },
        manifest.overrides,
    ))
}
