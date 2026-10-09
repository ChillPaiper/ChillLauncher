// Capabilities come from the native backend, rather than browser user-agent guesses.
export async function initPlatform() {
  const platform = await window.__TAURI__.core.invoke('get_launcher_platform');
  document.documentElement.dataset.platform = platform.os;
  return platform;
}
