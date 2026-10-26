import { setText } from './i18n.js';

const previous = new WeakMap();
const providerLabels = { microsoft: 'Вход через Microsoft', elyby: 'Вход через Ely.by', offline: 'Вход без авторизации' };

export function renderRoomMembers(root, members) {
  if (!root) return;
  const people = Array.isArray(members) ? members.slice(0, 14) : [];
  const signature = JSON.stringify(people);
  if (previous.get(root) === signature) return;
  previous.set(root, signature);
  root.replaceChildren();
  for (const person of people) {
    const profile = person.profile || {};
    const card = document.createElement('div'); card.className = 'room-member'; card.setAttribute('role', 'listitem');
    const avatar = document.createElement('div'); avatar.className = 'room-member-avatar'; avatar.setAttribute('aria-hidden', 'true');
    const name = typeof profile.nickname === 'string' ? profile.nickname.slice(0, 64) : '';
    if (typeof profile.avatar === 'string' && profile.avatar.length <= 2048 && /^data:image\/png;base64,[A-Za-z0-9+/]+=*$/.test(profile.avatar)) {
      const img = document.createElement('img'); img.src = profile.avatar; img.alt = ''; img.addEventListener('error', () => { img.remove(); avatar.textContent = name.slice(0, 2).toUpperCase() || '?'; }, { once: true }); avatar.append(img);
    } else if (name) {
      // A known public skin service is a fallback for peers with no cached texture.
      const img = document.createElement('img'); img.alt = '';
      img.src = `https://mc-heads.net/avatar/${encodeURIComponent(name)}/32`;
      img.addEventListener('error', () => { img.remove(); avatar.textContent = name.slice(0, 2).toUpperCase(); }, { once: true }); avatar.append(img);
    } else {
      avatar.textContent = '?';
    }
    const info = document.createElement('div'); info.className = 'room-member-info';
    const nickname = document.createElement('strong'); setText(nickname, name || `Участник ${Number(person.slot) || '?'}`, !name);
    const provider = document.createElement('span'); provider.className = 'room-member-provider'; setText(provider, providerLabels[profile.provider] || 'Старая версия лаунчера');
    info.append(nickname, provider);
    const badges = document.createElement('div'); badges.className = 'room-member-badges';
    for (const label of [person.host && 'Хозяин', person.self && 'Ты', person.connected === false && 'Восстанавливает связь']) {
      if (!label) continue; const badge = document.createElement('span'); setText(badge, label); badges.append(badge);
    }
    card.append(avatar, info, badges); root.append(card);
  }
}
