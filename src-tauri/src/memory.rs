//! One set of memory limits for the settings screen and the Java command line.
use crate::java::runtime::get_system_ram_mb;

const MIN: u32 = 512;

#[derive(serde::Serialize)]
pub struct GameMemory {
    total: u64,
    max: u32,
    recommended: u32,
    selected: u32,
    adjusted: bool,
    presets: Vec<u32>,
}

pub fn maximum(total: u64) -> u32 {
    total.saturating_sub(512).clamp(MIN as u64, 262_144) as u32
}

fn limits(total: u64, requested: Option<&str>) -> GameMemory {
    let max = maximum(total);
    let recommended = ((total / 1024).min(16) as u32 * 256).clamp(MIN, max);
    let previous = requested
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|n| *n > 0);
    let selected = previous.unwrap_or(recommended).clamp(MIN, max);
    // Keep round amounts even when firmware reserves some installed memory.
    let scale = (max / (6 * 1024)).max(1);
    let scale = 1u32 << scale.ilog2();
    let choices = match scale {
        1 => [1, 2, 3, 4, 6],
        2 => [2, 4, 6, 8, 12],
        n => [4, 2 * n, 3 * n, 4 * n, 6 * n],
    };
    let presets = choices
        .into_iter()
        .map(|gb| gb * 1024)
        .filter(|mb| *mb <= max)
        .collect();
    GameMemory {
        total,
        max,
        recommended,
        selected,
        adjusted: requested.is_some() && previous != Some(selected),
        presets,
    }
}

#[tauri::command]
pub fn game_memory(requested: Option<String>) -> GameMemory {
    limits(get_system_ram_mb(), requested.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_tracks_the_machine() {
        for (gb, buttons) in [
            (4, vec![1, 2, 3]),
            (8, vec![1, 2, 3, 4, 6]),
            (16, vec![2, 4, 6, 8, 12]),
            (32, vec![4, 8, 12, 16, 24]),
            (64, vec![4, 16, 24, 32, 48]),
        ] {
            let m = limits(gb * 1024, None);
            assert_eq!(
                m.presets,
                buttons.iter().map(|n| n * 1024u32).collect::<Vec<_>>()
            );
            assert_eq!(m.selected, (gb as u32 * 256).min(4096));
            assert!(!m.adjusted);
        }
    }

    #[test]
    fn stale_values_are_checked_before_play() {
        assert_eq!(limits(8192, Some("16384")).selected, 7680);
        assert!(limits(8192, Some("16384")).adjusted);
        assert_eq!(limits(8192, Some("3211")).selected, 3211);
        assert_eq!(limits(8192, Some("bad")).selected, 2048);
        assert_eq!(maximum(300_000), 262_144);
        for total in [
            900, 1024, 3990, 7891, 12142, 15999, 32_000, 131_000, 325_000,
        ] {
            let m = limits(total, Some("999999"));
            assert_eq!(m.selected, maximum(total));
            assert!(m.presets.windows(2).all(|p| p[0] < p[1]));
            assert!(m.presets.iter().all(|n| (MIN..=m.max).contains(n)));
        }
    }
}
