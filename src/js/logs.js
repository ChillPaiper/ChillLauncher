/**
 * logs.js — Game Console & Real-time Log Viewer
 */
import { toast } from './toast.js';

const { listen } = window.__TAURI__.event;

let isListening = false;
const maxLogLines = 2000;

export function openLogsModal() {
  const modal = document.getElementById('modal-logs');
  if (modal) {
    modal.classList.remove('hidden');
    const terminal = document.getElementById('logs-output');
    if (terminal) terminal.scrollTop = terminal.scrollHeight;
  }
}

export function onGameLaunchStarted(versionId, loader) {
  const statusPill = document.getElementById('logs-game-status');
  if (statusPill) {
    statusPill.className = 'logs-status running';
    statusPill.textContent = '● В игре';
  }
  appendLogLine(`[ChillLauncher] Запуск Minecraft ${versionId} (${loader || 'vanilla'})...`, 'log-system');
}

function escapeHtml(text) {
  const div = document.createElement('div');
  div.textContent = text;
  return div.innerHTML;
}

function appendLogLine(rawText, forceClass = null) {
  const terminal = document.getElementById('logs-output');
  if (!terminal) return;

  const lineEl = document.createElement('div');
  lineEl.className = 'log-line';

  if (forceClass) {
    lineEl.classList.add(forceClass);
  } else {
    const lower = rawText.toLowerCase();
    const isStack = rawText.startsWith('\tat ') || rawText.startsWith('    at ') || rawText.startsWith('Caused by:') || (rawText.includes('... ') && rawText.includes('more'));
    if (rawText.includes('[ERROR]') || rawText.includes('[FATAL]') || lower.includes('exception') || lower.includes('crash') || lower.includes('error:') || isStack) {
      lineEl.classList.add('log-err');
    } else if (rawText.includes('[WARN]') || rawText.includes('[WARNING]') || lower.startsWith('warning:') || lower.includes('warning:')) {
      lineEl.classList.add('log-warn');
    } else if (rawText.includes('[INFO]')) {
      lineEl.classList.add('log-info');
    } else if (rawText.includes('[DEBUG]')) {
      lineEl.classList.add('log-debug');
    }
  }

  lineEl.innerHTML = escapeHtml(rawText);
  terminal.appendChild(lineEl);

  // Keep max lines
  while (terminal.childElementCount > maxLogLines) {
    terminal.removeChild(terminal.firstElementChild);
  }

  const autoscroll = document.getElementById('logs-autoscroll');
  if (!autoscroll || autoscroll.checked) {
    terminal.scrollTop = terminal.scrollHeight;
  }
}

export async function initLogs() {
  const btnOpenLogs = document.getElementById('btn-open-logs');
  const modalLogs = document.getElementById('modal-logs');
  const modalLogsClose = document.getElementById('modal-logs-close');
  const btnCopyLogs = document.getElementById('btn-copy-logs');
  const btnClearLogs = document.getElementById('btn-clear-logs');
  const terminal = document.getElementById('logs-output');
  const statusPill = document.getElementById('logs-game-status');

  if (btnOpenLogs) {
    btnOpenLogs.addEventListener('click', openLogsModal);
  }

  const closeModal = () => {
    if (modalLogs) modalLogs.classList.add('hidden');
  };

  if (modalLogsClose) modalLogsClose.addEventListener('click', closeModal);
  if (modalLogs) {
    modalLogs.addEventListener('click', (e) => {
      if (e.target === modalLogs) closeModal();
    });
  }

  if (btnCopyLogs) {
    btnCopyLogs.addEventListener('click', async () => {
      if (!terminal) return;
      try {
        const text = terminal.innerText || terminal.textContent || '';
        await navigator.clipboard.writeText(text);
        toast('Логи скопированы в буфер обмена', 'success');
      } catch (err) {
        toast(`Не удалось скопировать: ${err}`, 'error');
      }
    });
  }

  if (btnClearLogs) {
    btnClearLogs.addEventListener('click', () => {
      if (terminal) {
        terminal.innerHTML = '<div class="log-line log-system">[ChillLauncher] Консоль очищена.</div>';
      }
    });
  }

  // Setup Tauri event listeners once
  if (!isListening && listen) {
    isListening = true;

    try {
      await listen('game-log', (event) => {
        const payload = event.payload;
        if (!payload) return;
        const text = payload.text || '';
        const stream = payload.stream;
        appendLogLine(text, stream === 'stderr' ? 'log-err' : null);
      });

      await listen('game-exit', (event) => {
        const payload = event.payload || {};
        const code = payload.code;
        const success = payload.success;

        if (statusPill) {
          if (success) {
            statusPill.className = 'logs-status finished';
            statusPill.textContent = '● Завершена';
          } else {
            statusPill.className = 'logs-status crashed';
            statusPill.textContent = `● Ошибка (${code ?? -1})`;
          }
        }

        if (success) {
          appendLogLine(`[ChillLauncher] Процесс Minecraft успешно завершён (код ${code ?? 0}).`, 'log-system');
        } else {
          appendLogLine(`[ChillLauncher] ВНИМАНИЕ: Процесс Minecraft завершился с кодом ошибки ${code ?? -1}.`, 'log-err');
          toast(`Minecraft завершился с ошибкой (код ${code ?? -1}). Откройте консоль для подробностей.`, 'error');
        }
      });
    } catch (err) {
      console.warn('Failed to register game log listeners:', err);
    }
  }
}
