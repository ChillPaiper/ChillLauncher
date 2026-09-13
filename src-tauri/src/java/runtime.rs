/// Java Runtime detection and system RAM query.

use crate::error::LauncherError;
use std::path::Path;

#[derive(Debug, Clone)]
struct JavaInstallation {
    path: String,
    major: u32,
}

fn parse_major_from_str(s: &str) -> Option<u32> {
    let mut clean = s;
    if let Some(pos) = clean.find("version \"") {
        let start = pos + 9;
        if clean.is_char_boundary(start) {
            clean = &clean[start..];
        }
    } else if let Some(pos) = clean.find("jdk-").or_else(|| clean.find("JDK-")) {
        let start = pos + 4;
        if clean.is_char_boundary(start) {
            clean = &clean[start..];
        }
    } else if let Some(pos) = clean.find("jre-").or_else(|| clean.find("JRE-")) {
        let start = pos + 4;
        if clean.is_char_boundary(start) {
            clean = &clean[start..];
        }
    }

    let parts: Vec<&str> = clean.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }

    if parts[0] == "1" && parts.len() > 1 {
        parts[1].parse::<u32>().ok()
    } else {
        parts[0].parse::<u32>().ok()
    }
}

fn probe_java_binary(path_str: &str) -> Option<JavaInstallation> {
    let p = Path::new(path_str);
    if !p.is_file() {
        return None;
    }

    let folder_name = p
        .parent()
        .and_then(|bin| bin.parent())
        .and_then(|root| root.file_name())
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let guessed_major = parse_major_from_str(&folder_name);

    let mut cmd = std::process::Command::new(path_str);
    cmd.arg("-version");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let output_res = cmd.output();
    if let Ok(output) = output_res {
        let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let major = parse_major_from_str(&text).or(guessed_major).unwrap_or(21);
        return Some(JavaInstallation {
            path: path_str.to_string(),
            major,
        });
    }

    if let Some(major) = guessed_major {
        return Some(JavaInstallation {
            path: path_str.to_string(),
            major,
        });
    }

    None
}

/// Collects all installed Java runtimes on the system.
fn collect_java_installations() -> Vec<JavaInstallation> {
    let mut list = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let candidates_dirs = if cfg!(target_os = "windows") {
        vec![
            r"C:\Program Files\Java",
            r"C:\Program Files\Eclipse Adoptium",
            r"C:\Program Files\Microsoft",
            r"C:\Program Files\BellSoft",
            r"C:\Program Files\Zulu",
            r"C:\Program Files (x86)\Java",
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            "/Library/Java/JavaVirtualMachines",
            "/usr/local/opt/openjdk/bin",
        ]
    } else {
        vec![
            "/usr/lib/jvm",
            "/usr/local/lib/jvm",
        ]
    };

    // 1. Scan candidate base dirs
    for base in candidates_dirs {
        if let Ok(entries) = std::fs::read_dir(base) {
            for entry in entries.flatten() {
                let bin = if cfg!(target_os = "windows") {
                    entry.path().join("bin").join("java.exe")
                } else {
                    entry.path().join("bin").join("java")
                };

                let bin_str = bin.to_string_lossy().to_string();
                if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                    if let Some(inst) = probe_java_binary(&bin_str) {
                        list.push(inst);
                    }
                }
            }
        }
    }

    // 2. JAVA_HOME and JDK_HOME
    for env_key in &["JAVA_HOME", "JDK_HOME"] {
        if let Ok(home) = std::env::var(env_key) {
            let bin = if cfg!(target_os = "windows") {
                Path::new(&home).join("bin").join("java.exe")
            } else {
                Path::new(&home).join("bin").join("java")
            };
            let bin_str = bin.to_string_lossy().to_string();
            if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&bin_str) {
                    list.push(inst);
                }
            }
        }
    }

    // 3. PATH java
    if let Ok(path_var) = std::env::var("PATH") {
        let sep = if cfg!(target_os = "windows") { ';' } else { ':' };
        for part in path_var.split(sep) {
            let bin = if cfg!(target_os = "windows") {
                Path::new(part).join("bin").join("java.exe")
            } else {
                Path::new(part).join("bin").join("java")
            };
            let bin_str = bin.to_string_lossy().to_string();
            if bin.is_file() && seen.insert(bin_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&bin_str) {
                    list.push(inst);
                }
            }
            // Direct binary path in PATH
            let direct = if cfg!(target_os = "windows") {
                Path::new(part).join("java.exe")
            } else {
                Path::new(part).join("java")
            };
            let direct_str = direct.to_string_lossy().to_string();
            if direct.is_file() && seen.insert(direct_str.to_lowercase()) {
                if let Some(inst) = probe_java_binary(&direct_str) {
                    list.push(inst);
                }
            }
        }
    }

    // 4. Fallback "java" command
    if list.is_empty() {
        let mut cmd = std::process::Command::new("java");
        cmd.arg("-version");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        if let Ok(output) = cmd.output() {
            let text = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            let major = parse_major_from_str(&text).unwrap_or(21);
            list.push(JavaInstallation {
                path: "java".to_string(),
                major,
            });
        }
    }

    list
}

pub fn mc_version_to_java_major(version_id: &str) -> u32 {
    let clean = version_id.trim();
    if clean.starts_with("26.") {
        return 25;
    }

    // Handle snapshots e.g. "24w14a", "25w01a"
    if clean.len() >= 5 && clean.chars().take(2).all(|c| c.is_ascii_digit()) && clean.chars().nth(2) == Some('w') {
        if let Ok(year) = clean[..2].parse::<u32>() {
            if year >= 24 {
                return 21;
            } else if year >= 21 {
                return 17;
            } else {
                return 8;
            }
        }
    }

    // Handle semantic versioning "1.X.Y"
    if clean.starts_with("1.") {
        let parts: Vec<&str> = clean[2..].split('.').collect();
        if let Ok(minor) = parts[0].parse::<u32>() {
            if minor >= 21 {
                return 21;
            } else if minor == 20 {
                let patch = parts.get(1).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
                if patch >= 5 {
                    return 21;
                } else {
                    return 17;
                }
            } else if minor >= 17 {
                return 17;
            } else {
                return 8;
            }
        }
    }

    // Fallback based on starts_with
    if clean.starts_with("1.20.5") || clean.starts_with("1.20.6") || clean.starts_with("1.21") {
        21
    } else if clean.starts_with("1.17") || clean.starts_with("1.18") || clean.starts_with("1.19") || clean.starts_with("1.20") {
        17
    } else {
        8
    }
}

pub fn find_or_detect_java() -> Result<String, LauncherError> {
    find_java_for_version(None)
}

pub fn find_java_for_version(required_major: Option<u32>) -> Result<String, LauncherError> {
    let installations = collect_java_installations();
    if installations.is_empty() {
        return Err(LauncherError::JavaNotFound(
            "Java не найдена. Пожалуйста, установите Java 21 LTS: https://adoptium.net".to_string(),
        ));
    }

    let req = required_major.unwrap_or(21);

    // 1. Exact match
    if let Some(exact) = installations.iter().find(|i| i.major == req) {
        return Ok(exact.path.clone());
    }

    // 2. Older versions requiring Java 8 (MC <= 1.16.5):
    // Prioritize Java 8, then Java 11 or 17 (do not pick Java 21+)
    if req <= 8 {
        let compatible: Vec<&JavaInstallation> = installations.iter().filter(|i| i.major <= 17).collect();
        if let Some(best) = compatible.iter().min_by_key(|i| (i.major as i32 - req as i32).abs()) {
            return Ok(best.path.clone());
        }

        // If only Java > 17 is present, return a helpful error instead of letting game crash with Pack200 / class version error
        return Err(LauncherError::JavaNotFound(format!(
            "Для запуска старых версий (1.16.5 и ниже) требуется Java 8 (или 11/17), но найдена только Java {}. Установите Java 8 или 17: https://adoptium.net",
            installations[0].major
        )));
    }

    // 3. Modern versions requiring Java <= 21 (like Minecraft 1.20 - 1.21.x):
    // Prioritize Java <= 22 to avoid ASM class version 70 error in Forge/NeoForge
    if req <= 21 {
        let compatible: Vec<&JavaInstallation> = installations.iter().filter(|i| i.major <= 22).collect();
        if let Some(best) = compatible.iter().min_by_key(|i| (i.major as i32 - req as i32).abs()) {
            return Ok(best.path.clone());
        }

        // If only Java > 22 is present, return a helpful error instead of letting game crash with ASM error
        if installations.iter().all(|i| i.major > 22) {
            return Err(LauncherError::JavaNotFound(format!(
                "Для запуска требуется Java {} (максимум Java 22), но установлена только Java {}. Установите Java 21 LTS: https://adoptium.net",
                req, installations[0].major
            )));
        }
    }

    // 4. Closest match overall
    let closest = installations.iter().min_by_key(|i| {
        (i.major as i32 - req as i32).abs()
    });

    if let Some(best) = closest {
        return Ok(best.path.clone());
    }

    Ok(installations[0].path.clone())
}

/// Get total system RAM in MB using platform-specific methods.
pub fn get_system_ram_mb() -> u64 {
    #[cfg(target_os = "windows")]
    {
        use std::mem;

        #[allow(non_camel_case_types)]
        #[repr(C)]
        struct MEMORYSTATUSEX {
            dw_length: u32,
            dw_memory_load: u32,
            ull_total_phys: u64,
            ull_avail_phys: u64,
            ull_total_page_file: u64,
            ull_avail_page_file: u64,
            ull_total_virtual: u64,
            ull_avail_virtual: u64,
            ull_avail_extended_virtual: u64,
        }

        extern "system" {
            fn GlobalMemoryStatusEx(lp_buffer: *mut MEMORYSTATUSEX) -> i32;
        }

        let mut status: MEMORYSTATUSEX = unsafe { mem::zeroed() };
        status.dw_length = mem::size_of::<MEMORYSTATUSEX>() as u32;
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        if ok != 0 {
            return status.ull_total_phys / 1024 / 1024;
        }
    }

    // Fallback: 8 GB
    8192
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_major_from_str() {
        assert_eq!(parse_major_from_str("openjdk version \"21.0.2\" 2024-01-16"), Some(21));
        assert_eq!(parse_major_from_str("java version \"1.8.0_381\""), Some(8));
        assert_eq!(parse_major_from_str("jdk-17.0.9"), Some(17));
        assert_eq!(parse_major_from_str("jre-8u391"), Some(8));
        assert_eq!(parse_major_from_str("invalid"), None);
    }

    #[test]
    fn test_mc_version_to_java_major() {
        assert_eq!(mc_version_to_java_major("1.7.10"), 8);
        assert_eq!(mc_version_to_java_major("1.12.2"), 8);
        assert_eq!(mc_version_to_java_major("1.16.5"), 8);
        assert_eq!(mc_version_to_java_major("1.17.1"), 17);
        assert_eq!(mc_version_to_java_major("1.20.1"), 17);
        assert_eq!(mc_version_to_java_major("1.20.4"), 17);
        assert_eq!(mc_version_to_java_major("1.20.5"), 21);
        assert_eq!(mc_version_to_java_major("1.21.1"), 21);
        assert_eq!(mc_version_to_java_major("1.22.0"), 21);
        assert_eq!(mc_version_to_java_major("24w14a"), 21);
        assert_eq!(mc_version_to_java_major("23w40a"), 17);
        assert_eq!(mc_version_to_java_major("20w45a"), 8);
    }
}
