// ═══════════════════════════════════════════════════════════════
// ChillLauncher — Custom Liquid Glass Select Dropdown Component
// Replaces native select dropdown with purple highlight & white text
// ═══════════════════════════════════════════════════════════════

export function setupCustomSelect(selectEl) {
  if (!selectEl || selectEl.dataset.customized === 'true') return;
  selectEl.dataset.customized = 'true';

  const wrap = selectEl.parentElement;
  if (!wrap) return;

  // Visually hide native select, keeping it fully functional in DOM
  selectEl.style.display = 'none';

  // Remove old static select-arrow if present
  const oldArrow = wrap.querySelector('.select-arrow');
  if (oldArrow) oldArrow.remove();

  // Create custom trigger button
  const trigger = document.createElement('div');
  trigger.className = 'custom-select-trigger select-styled';
  trigger.tabIndex = 0;
  trigger.setAttribute('role', 'button');

  const valueSpan = document.createElement('span');
  valueSpan.className = 'custom-select-value';

  const arrow = document.createElement('div');
  arrow.className = 'select-arrow';
  arrow.textContent = '▾';

  trigger.appendChild(valueSpan);
  trigger.appendChild(arrow);
  wrap.appendChild(trigger);

  // Create dropdown menu container
  const menu = document.createElement('div');
  menu.className = 'custom-select-menu hidden';
  wrap.appendChild(menu);

  const updateTriggerText = () => {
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

    valueSpan.innerHTML = '';
    if (hasCheck) {
      const checkBadge = document.createElement('span');
      checkBadge.className = 'select-item-check';
      checkBadge.textContent = '✓';
      valueSpan.appendChild(checkBadge);
    }
    const txtNode = document.createElement('span');
    txtNode.className = 'select-item-label';
    txtNode.textContent = cleanText;
    valueSpan.appendChild(txtNode);
  };

  const appendOptionItem = (opt, currentValue) => {
    const item = document.createElement('div');
    const isSelected = opt.value === currentValue;
    item.className = 'custom-select-item' + (isSelected ? ' selected' : '');
    item.dataset.value = opt.value;

    const rawText = opt.textContent || '';
    const hasCheck = rawText.includes('✓');
    const cleanText = rawText.replace(/✓\s*/g, '').trim();

    if (hasCheck) {
      const checkBadge = document.createElement('span');
      checkBadge.className = 'select-item-check';
      checkBadge.textContent = '✓';
      item.appendChild(checkBadge);
    }

    const labelSpan = document.createElement('span');
    labelSpan.className = 'select-item-label';
    labelSpan.textContent = cleanText;
    item.appendChild(labelSpan);

    item.addEventListener('click', (e) => {
      e.preventDefault();
      e.stopPropagation();
      selectEl.value = opt.value;
      updateTriggerText();
      closeMenu();
      selectEl.dispatchEvent(new Event('change', { bubbles: true }));
    });

    menu.appendChild(item);
  };

  const renderMenu = () => {
    menu.innerHTML = '';
    const currentValue = selectEl.value;

    Array.from(selectEl.children).forEach(child => {
      const tag = child.tagName.toLowerCase();
      if (tag === 'optgroup') {
        const grpTitle = document.createElement('div');
        grpTitle.className = 'custom-select-group';
        grpTitle.textContent = child.label;
        menu.appendChild(grpTitle);

        Array.from(child.children).forEach(opt => appendOptionItem(opt, currentValue));
      } else if (tag === 'option') {
        if (child.disabled) {
          const grpTitle = document.createElement('div');
          grpTitle.className = 'custom-select-group';
          const cleanGroup = child.textContent.replace(/^[─\s-]+|[─\s-]+$/g, '').trim();
          grpTitle.textContent = cleanGroup;
          menu.appendChild(grpTitle);
        } else {
          appendOptionItem(child, currentValue);
        }
      }
    });
  };

  const openMenu = () => {
    // Close other open custom dropdowns
    document.querySelectorAll('.custom-select-menu:not(.hidden)').forEach(m => {
      if (m !== menu) {
        m.classList.add('hidden');
        m.previousElementSibling?.classList.remove('open');
        if (m.parentElement) m.parentElement.style.zIndex = '';
      }
    });

    renderMenu();
    menu.classList.remove('hidden');
    trigger.classList.add('open');
    wrap.style.zIndex = '9999';

    const selectedItem = menu.querySelector('.custom-select-item.selected');
    if (selectedItem) {
      // Safely scroll only the dropdown menu container itself, avoiding document/sidebar scroll
      menu.scrollTop = Math.max(0, selectedItem.offsetTop - 36);
    }
  };

  const closeMenu = () => {
    menu.classList.add('hidden');
    trigger.classList.remove('open');
    wrap.style.zIndex = '';
  };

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
      closeMenu();
    }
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
  });
  observer.observe(selectEl, { childList: true, subtree: true, attributes: true });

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
}
