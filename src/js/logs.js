import { setText, setHTML } from './i18n.js';
/**
 * logs.js — Game Console & Real-time Log Viewer
 */
import { toast } from './toast.js';

const { listen } = window.__TAURI__.event;

let isListening = false;
const maxLogLines = 2000;
const maxBufferedLogLines = 6000;
const logBuffer = [];

const crashSignatures = [
  {
    pattern: /unsupportedclassversionerror|class file version .*only recognizes/i,
    message: 'Выбрана несовместимая Java. Переустановите версию игры, чтобы лаунчер заново подготовил среду запуска.',
  },
  {
    pattern: /outofmemoryerror|could not reserve enough space|insufficient memory/i,
    message: 'Minecraft не хватило памяти. Уменьшите выделенную ОЗУ или закройте тяжёлые программы.',
  },
  {
    pattern: /glfw error 65542|does not support opengl|pixel format not accelerated|opengl.*not supported/i,
    message: 'Видеодрайвер не предоставляет нужную версию OpenGL. Обновите драйвер видеокарты и проверьте поддержку Minecraft вашим GPU.',
  },
  {
    pattern: /exception_access_violation|problematic frame:.*\.(?:dll|so|dylib)/is,
    message: 'Сбой произошёл в нативной библиотеке или видеодрайвере. Обновите драйвер и временно отключите графические моды.',
  },
  {
    pattern: /mixin.*(?:failed|error)|modresolutionexception|incompatible mod set|requires version .* of/i,
    message: 'Обнаружен конфликт или несовместимая версия мода. Проверьте последние установленные моды и их зависимости.',
  },
  {
    pattern: /noclassdeffounderror|classnotfoundexception/i,
    message: 'Не найдена Java-библиотека или зависимость мода. Переустановите версию игры и проверьте зависимости модов.',
  },
  {
    pattern: /failed to load registries|errors in currently selected datapacks|failed to load datapacks/i,
    message: 'Мир не загрузился из-за несовместимого мода или датапака. Проверьте набор модов и папку datapacks этого мира.',
  },
];

function analyzeCrash(code) {
  const recent = logBuffer.slice(-2000).join('\n');
  const match = crashSignatures.find((signature) => signature.pattern.test(recent));
  return match?.message || `Minecraft завершился с кодом ${code ?? -1}. Подробности сохранены в консоли лаунчера.`;
}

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
    setText(statusPill, 'В игре');
  }
  appendLogLine(`[ChillLauncher] Запуск Minecraft ${versionId} (${loader || 'vanilla'})...`, 'log-system');
}

function escapeHtml(text) {
  const div = document.createElement('div');
  setText(div, text);
  return div.innerHTML;
}

function appendLogLine(rawText, forceClass = null) {
  const bufferedText = String(rawText).slice(0, 8192);
  logBuffer.push(bufferedText);
  if (logBuffer.length > maxBufferedLogLines) {
    logBuffer.splice(0, logBuffer.length - maxBufferedLogLines);
  }

  const terminal = document.getElementById('logs-output');
  if (!terminal) return;

  const lineEl = document.createElement('div');
  lineEl.className = 'log-line';

  if (forceClass) {
    lineEl.classList.add(forceClass);
  } else {
    const lower = bufferedText.toLowerCase();
    const isStack = bufferedText.startsWith('\tat ') || bufferedText.startsWith('    at ') || bufferedText.startsWith('Caused by:') || (bufferedText.includes('... ') && bufferedText.includes('more'));
    if (bufferedText.includes('[ERROR]') || bufferedText.includes('[FATAL]') || lower.includes('exception') || lower.includes('crash') || lower.includes('error:') || isStack) {
      lineEl.classList.add('log-err');
    } else if (bufferedText.includes('[WARN]') || bufferedText.includes('[WARNING]') || lower.startsWith('warning:') || lower.includes('warning:')) {
      lineEl.classList.add('log-warn');
    } else if (bufferedText.includes('[INFO]')) {
      lineEl.classList.add('log-info');
    } else if (bufferedText.includes('[DEBUG]')) {
      lineEl.classList.add('log-debug');
    }
  }

  setHTML(lineEl, escapeHtml(bufferedText));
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
      logBuffer.splice(0, logBuffer.length);
      if (terminal) {
        setHTML(terminal, '<div class="log-line log-system">[ChillLauncher] Консоль очищена.</div>');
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
            setText(statusPill, 'Завершена');
          } else {
            statusPill.className = 'logs-status crashed';
            setText(statusPill, `Ошибка (${code ?? -1})`);
          }
        }

        if (success) {
          appendLogLine(`[ChillLauncher] Процесс Minecraft успешно завершён (код ${code ?? 0}).`, 'log-system');
        } else {
          appendLogLine(`[ChillLauncher] ВНИМАНИЕ: Процесс Minecraft завершился с кодом ошибки ${code ?? -1}.`, 'log-err');
          const diagnosis = analyzeCrash(code);
          appendLogLine(`[ChillLauncher] Возможная причина: ${diagnosis}`, 'log-system');
          toast(diagnosis, 'error');
          openLogsModal();
        }
      });
    } catch (err) {
      console.warn('Failed to register game log listeners:', err);
    }
  }
}
