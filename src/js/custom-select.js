import { setText, setHTML, setAttr } from './i18n.js';
import { setVersionSearchQuery } from './versions.js';

export function setupCustomSelect(selectEl) {
  if (!selectEl || selectEl.dataset.customized === 'true') return;
  selectEl.dataset.customized = 'true';

  const wrap = selectEl.parentElement;
  if (!wrap) return;

  // Visually hide native select, keeping it fully functional in DOM
  selectEl.style.display = 'none';

  // Create custom trigger button
  const trigger = document.createElement('div');
  trigger.className = 'custom-select-trigger select-styled';
  trigger.tabIndex = 0;
  trigger.setAttribute('role', 'button');
  trigger.setAttribute('aria-haspopup', 'listbox');
  trigger.setAttribute('aria-expanded', 'false');
  const title = selectEl.labels?.[0]?.id;
  if (selectEl.hasAttribute('aria-label')) trigger.setAttribute('aria-label', selectEl.getAttribute('aria-label'));
  else trigger.setAttribute('aria-labelledby', [title, selectEl.id + '-value'].filter(Boolean).join(' '));

  const valueSpan = document.createElement('span');
  valueSpan.className = 'custom-select-value';
  valueSpan.id = selectEl.id + '-value';

  trigger.appendChild(valueSpan);
  wrap.appendChild(trigger);

  // Create dropdown menu container
  const menu = document.createElement('div');
  menu.className = 'custom-select-menu hidden';
  menu.setAttribute('role', 'listbox');
  menu.id = selectEl.id + '-menu';
  trigger.setAttribute('aria-controls', menu.id);
  wrap.appendChild(menu);

  let searchInput = null;
  let clearBtn = null;

  const isMainVersionSearch = selectEl.id === 'version-select';
  const isServerVersionSearch = selectEl.id === 'server-version';
  const localSearch = selectEl.dataset.search;
  if (isMainVersionSearch || isServerVersionSearch || localSearch) {
    menu.classList.add('has-search');
    const searchWrap = document.createElement('div');
    searchWrap.className = 'custom-select-search-wrap';
    setHTML(searchWrap, `
      <input type="text" class="custom-select-search-input" placeholder="Поиск версии (1.20, 1.16, 24w...)" spellcheck="false" autocomplete="off" />
      <button type="button" class="custom-select-search-clear" title="Очистить" style="display: none;">✕</button>
    `);
    menu.appendChild(searchWrap);

    searchInput = searchWrap.querySelector('.custom-select-search-input');
    clearBtn = searchWrap.querySelector('.custom-select-search-clear');
    if (isServerVersionSearch || localSearch) setAttr(searchInput, 'placeholder', localSearch || 'Поиск версии...');
    searchInput.setAttribute('aria-label', searchInput.placeholder);

    searchWrap.addEventListener('click', (e) => e.stopPropagation());

    searchInput.addEventListener('input', (e) => {
      const q = e.target.value;
      if (clearBtn) clearBtn.style.display = q ? 'block' : 'none';
      if (isMainVersionSearch) setVersionSearchQuery(q);
      else filterLocalItems(q);
    });

    clearBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      searchInput.value = '';
      clearBtn.style.display = 'none';
      if (isMainVersionSearch) setVersionSearchQuery('');
      else filterLocalItems('');
      searchInput.focus();
    });

    searchInput.addEventListener('keydown', (e) => {
      e.stopPropagation();
      if (e.key === 'Escape') {
        e.preventDefault();
        closeMenu();
        trigger.focus({preventScroll:true});
      } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const matches = itemsScroll.querySelectorAll('.custom-select-item:not([hidden])');
        (e.key === 'ArrowDown' ? matches[0] : matches[matches.length-1])?.focus();
      } else if (e.key === 'Enter') {
        e.preventDefault();
        const firstItem = itemsScroll.querySelector('.custom-select-item:not([hidden])');
        if (firstItem) {
          firstItem.click();
        }
      }
    });
  }

  const itemsScroll = document.createElement('div');
  itemsScroll.className = 'custom-select-items-scroll';
  menu.appendChild(itemsScroll);

  const filterLocalItems = (query) => {
    const needle = query.trim().toLocaleLowerCase();
    itemsScroll.querySelector('.manual-version')?.remove();
    itemsScroll.querySelector('.select-empty')?.remove();
    itemsScroll.querySelectorAll('.custom-select-item').forEach(item => {
      item.hidden = !!needle && !item.textContent.toLocaleLowerCase().includes(needle);
    });
    if (!localSearch) return;
    if (selectEl.hasAttribute('data-manual-version') && /^[0-9][0-9a-z._-]{0,29}$/i.test(needle) &&
        !Array.from(selectEl.options).some(o => o.value.toLowerCase() === needle)) {
      // Keep manual entry available when the remote version catalogue is offline.
      const option = new Option('Использовать ' + query.trim(), query.trim());
      appendOptionItem(option, '');
      itemsScroll.lastElementChild.classList.add('manual-version');
    }
    if (!itemsScroll.querySelector('.custom-select-item:not([hidden])')) {
      const empty = document.createElement('div');
      empty.className = 'custom-select-group select-empty';
      setText(empty, 'Ничего не найдено');
      itemsScroll.appendChild(empty);
    }
    itemsScroll.scrollTop = 0;
  };

  const updateTriggerText = () => {
    trigger.setAttribute('aria-disabled', String(selectEl.disabled));
    trigger.tabIndex = selectEl.disabled ? -1 : 0;
    let selectedOpt = null;
    if (selectEl.value) {
      selectedOpt = Array.from(selectEl.options).find(o => o.value === selectEl.value && !o.disabled);
    }
    if (!selectedOpt && selectEl.selectedIndex >= 0) {
      const opt = selectEl.options[selectEl.selectedIndex];
      if (opt && !opt.disabled) selectedOpt = opt;
    }
    if (!selectedOpt) {
      selectedOpt = Array.from(selectEl.options).find(o => !o.disabled);
    }
    const rawText = selectedOpt ? selectedOpt.textContent : '—';
    const hasCheck = rawText.includes('✓');
    const cleanText = rawText.replace(/✓\s*/g, '').trim();

    setHTML(valueSpan, '');
    if (hasCheck) {
      const checkBadge = document.createElement('span');
      checkBadge.className = 'select-item-check';
      setText(checkBadge, '✓');
      valueSpan.appendChild(checkBadge);
    }
    const txtNode = document.createElement('span');
    txtNode.className = 'select-item-label';
    setText(txtNode, cleanText);
    valueSpan.appendChild(txtNode);
  };

  const appendOptionItem = (opt, currentValue) => {
    const item = document.createElement('div');
    if (opt.hidden) return;
    const isSelected = opt.value === currentValue;
    item.className = 'custom-select-item' + (isSelected ? ' selected' : '');
    item.dataset.value = opt.value;
    item.setAttribute('role', 'option');
    item.setAttribute('aria-selected', String(isSelected));
    item.tabIndex = -1;

    const rawText = opt.textContent || '';
    const hasCheck = rawText.includes('✓');
    const cleanText = rawText.replace(/✓\s*/g, '').trim();

    if (hasCheck) {
      const checkBadge = document.createElement('span');
      checkBadge.className = 'select-item-check';
      setText(checkBadge, '✓');
      item.appendChild(checkBadge);
    }

    const labelSpan = document.createElement('span');
    labelSpan.className = 'select-item-label';
    setText(labelSpan, cleanText);
    item.appendChild(labelSpan);

    item.addEventListener('click', (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (selectEl.disabled) return;
      if (item.classList.contains('manual-version')) selectEl.add(new Option(opt.value, opt.value));
      selectEl.value = opt.value;
      updateTriggerText();
      selectEl.dispatchEvent(new Event('change', { bubbles: true }));
      closeMenu();
    });

    itemsScroll.appendChild(item);
  };

  const renderMenu = () => {
    setHTML(itemsScroll, '');
    const currentValue = selectEl.value;

    Array.from(selectEl.children).forEach(child => {
      const tag = child.tagName.toLowerCase();
      if (tag === 'optgroup') {
        const grpTitle = document.createElement('div');
        grpTitle.className = 'custom-select-group';
        setText(grpTitle, child.label);
        itemsScroll.appendChild(grpTitle);

        Array.from(child.children).forEach(opt => appendOptionItem(opt, currentValue));
      } else if (tag === 'option') {
        if (child.disabled) {
          const grpTitle = document.createElement('div');
          grpTitle.className = 'custom-select-group';
          const cleanGroup = child.textContent.replace(/^[─\s-]+|[─\s-]+$/g, '').trim();
          setText(grpTitle, cleanGroup);
          itemsScroll.appendChild(grpTitle);
        } else {
          appendOptionItem(child, currentValue);
        }
      }
    });
    if (selectEl.id === 'loader-select') {
      const heading = document.createElement('div');
      heading.className = 'custom-select-group';
      setText(heading, 'Каталоги');
      itemsScroll.appendChild(heading);
      for (const [label, eventName] of [
        ['CurseForge · моды и сборки', 'open-curseforge-catalog'],
        ['Плагины · свой сервер', 'open-plugin-catalog'],
      ]) {
        const action = document.createElement('div');
        action.className = 'custom-select-item custom-select-action';
        action.setAttribute('role', 'option');
        action.setAttribute('aria-selected', 'false');
        action.tabIndex = -1;
        const text = document.createElement('span');
        text.className = 'select-item-label';
        setText(text, label);
        action.appendChild(text);
        action.addEventListener('click', event => {
          event.preventDefault();
          event.stopPropagation();
          if (selectEl.disabled) return;
          closeMenu();
          window.dispatchEvent(new CustomEvent(eventName));
        });
        itemsScroll.appendChild(action);
      }
    }
    if ((isServerVersionSearch || localSearch) && searchInput?.value) filterLocalItems(searchInput.value);
  };

  const openMenu = () => {
    if (selectEl.disabled) return;
    // Close other open custom dropdowns
    document.querySelectorAll('.custom-select-menu:not(.hidden)').forEach(m => {
      if (m !== menu) {
        if (m.dismissSelect) { m.dismissSelect(); return; }
        m.classList.add('hidden');
        m.previousElementSibling?.classList.remove('open');
        m.previousElementSibling?.setAttribute('aria-expanded', 'false');
        if (m.parentElement) m.parentElement.style.zIndex = '';
      }
    });

    renderMenu();
    const bounds = wrap.closest('#cs-scroll, .modal-box')?.getBoundingClientRect();
    const triggerBounds = trigger.getBoundingClientRect();
    const top = bounds?.top ?? 0;
    const bottom = bounds?.bottom ?? window.innerHeight;
    const below = bottom - triggerBounds.bottom - 8;
    const above = triggerBounds.top - top - 8;
    const wanted = menu.classList.contains('has-search') ? 330 : 290;
    const openUp = below < wanted && above > below;
    menu.classList.toggle('open-up', openUp);
    menu.style.maxHeight = `${Math.max(110, Math.min(wanted, openUp ? above : below))}px`;
    menu.classList.remove('hidden');
    trigger.classList.add('open');
    trigger.setAttribute('aria-expanded', 'true');
    wrap.style.zIndex = '9999';

    if (searchInput) {
      setTimeout(() => {
        if (!menu.classList.contains('hidden') && document.activeElement?.getAttribute('role') !== 'option') {
          searchInput.focus({ preventScroll: true });
          searchInput.select();
        }
      }, 50);
    }

    // The list opens at its start; it scrolls (only itself, never the page) just far
    // enough to show the selected item when that item would be out of sight.
    const selectedItem = itemsScroll.querySelector('.custom-select-item.selected');
    const itemTop = selectedItem ? selectedItem.offsetTop - itemsScroll.offsetTop : 0;
    const inSight = !selectedItem || itemTop + selectedItem.offsetHeight <= itemsScroll.clientHeight;
    itemsScroll.scrollTop = inSight ? 0 : Math.max(0, itemTop - 36);
  };

  const closeMenu = () => {
    menu.classList.add('hidden');
    trigger.classList.remove('open');
    trigger.setAttribute('aria-expanded', 'false');
    wrap.style.zIndex = '';
    if (searchInput && searchInput.value) {
      searchInput.value = '';
      if (clearBtn) clearBtn.style.display = 'none';
      if (isMainVersionSearch) setVersionSearchQuery('');
      else filterLocalItems('');
    }
  };

  menu.dismissSelect = closeMenu;
  trigger.addEventListener('click', (e) => {
    e.stopPropagation();
    if (menu.classList.contains('hidden')) {
      openMenu();
    } else {
      closeMenu();
    }
  });

  trigger.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      if (menu.classList.contains('hidden')) {
        openMenu();
      } else {
        closeMenu();
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeMenu();
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (menu.classList.contains('hidden')) openMenu();
      const items = [...itemsScroll.querySelectorAll('.custom-select-item:not([hidden])')];
      (e.key === 'ArrowDown' ? items[0] : items.at(-1))?.focus();
    }
  });

  menu.addEventListener('keydown', (e) => {
    if (!['ArrowDown', 'ArrowUp', 'Enter', ' ', 'Escape'].includes(e.key) || e.target === searchInput) return;
    e.preventDefault();
    e.stopPropagation();
    const items = [...itemsScroll.querySelectorAll('.custom-select-item:not([hidden])')];
    const index = items.indexOf(document.activeElement);
    if (e.key === 'Escape') { closeMenu(); trigger.focus(); }
    else if (e.key === 'Enter' || e.key === ' ') { items[index]?.click(); trigger.focus(); }
    else items[(index + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length]?.focus();
  });

  // Close on outside click
  document.addEventListener('click', (e) => {
    if (!wrap.contains(e.target)) {
      closeMenu();
    }
  });

  // Intercept .value setter to automatically update trigger on JS changes
  const origValueDesc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value');
  if (origValueDesc && origValueDesc.set) {
    Object.defineProperty(selectEl, 'value', {
      get() {
        return origValueDesc.get.call(this);
      },
      set(val) {
        origValueDesc.set.call(this, val);
        updateTriggerText();
      },
      configurable: true
    });
  }

  // Observe select element for DOM option changes from JS
  const observer = new MutationObserver(() => {
    updateTriggerText();
    if (selectEl.disabled) closeMenu();
    if (!menu.classList.contains('hidden')) {
      renderMenu();
    }
  });
  observer.observe(selectEl, { childList: true, subtree: true, attributes: true, characterData: true });
  window.addEventListener('language-changed', () => {
    updateTriggerText();
    if (!menu.classList.contains('hidden')) renderMenu();
  });
  window.addEventListener('settings-form-restored', () => {
    closeMenu();
    updateTriggerText();
  });

  selectEl.addEventListener('change', () => {
    updateTriggerText();
  });

  updateTriggerText();
}

export function initCustomSelects() {
  const versionSelect = document.getElementById('version-select');
  const loaderSelect = document.getElementById('loader-select');
  if (versionSelect) setupCustomSelect(versionSelect);
  if (loaderSelect) setupCustomSelect(loaderSelect);
  ['server-platform', 'server-version', 'server-ram', 'server-cpu', 'server-online-mode', 'language-select', 'launcher-behavior', 'content-provider', 'build-version', 'build-loader', 'look-motion', 'look-picture-fit'].forEach(id => {
    setupCustomSelect(document.getElementById(id));
  });
}
