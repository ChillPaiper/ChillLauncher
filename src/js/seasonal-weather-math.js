const clamp = value => Math.max(0, Math.min(1, value));
const smooth = value => { const t = clamp(value); return t * t * (3 - 2 * t); };

// Canvas ignores alpha outside [0, 1]; keep it valid even after a particle exits.
export function edgeOpacity(x, y, width, height) {
  return smooth(Math.min(x / 38, (width - x) / 38, y / 48, (height - y) / 110));
}

export function landingOpacity(seconds) {
  return 1 - smooth(seconds / 1.3);
}
